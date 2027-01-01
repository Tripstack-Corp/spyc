//! Pure input routing. Where does an incoming key OR paste go?
//!
//! Before this module, every dispatch decision lived as an inline
//! guard inside `App::handle_key`. Five separate routing-shape bugs
//! shipped within a week (paste leak in `top_overlay` (#75); chord
//! swallowed in TopPane pager (#78); chord swallowed in LowerPane
//! pager (#80); exited-tab dropped on `^a` (#81); plus the original
//! V-key bug that motivated the `top_overlay` meta-escape in the
//! first place). The cleanup filed in v1.50.25 called for centralizing
//! these into one place — this is that place.
//!
//! `route_input(snap, kind)` is a **pure function** of a small `Copy`
//! `RouteSnapshot` — no `&App`, no side effects. It returns an
//! [`InputSink`] covering BOTH the transient modal overlays (the
//! [`Modal`] axis — finder, capture, dismiss-hold, quick-select,
//! harpoon, which eat all input) and the content destinations of the
//! focused region (driven by the authoritative `state.focus`). Both
//! `handle_key` and `handle_paste` dispatch on it via an **exhaustive
//! match**, so the two input kinds cannot drift — a paste lands wherever
//! a non-meta key would (it's never a meta-chord). The test module
//! doubles as the regression matrix for the bugs above.

use crossterm::event::KeyEvent;

use crate::ui::pager::Mount;

use super::file_ops::still::TypedKey;
use super::modal::{Modal, ModalSnapshot, active_modal};
use super::state::Focus;
use super::{App, Mode};

/// Which kind of input event is being routed. A key may be a meta-chord
/// (which escapes most content sinks to the resolver so `^a-j` works while
/// a pane/pager is focused); a **paste is always content** (never a
/// meta-chord), so it routes wherever a non-meta key would. The paste text
/// is passed separately to the dispatcher — the router only needs the
/// discriminant.
#[derive(Debug, Clone, Copy)]
pub(super) enum InputKind {
    Key(KeyEvent),
    Paste,
}

/// Where an incoming input event (key or paste) is dispatched. The
/// **modal** variants — a transient overlay swallowing all input — take
/// precedence over the **content** variants — the persistent region that
/// owns input. `route_input` returns this for both keys and paste, and
/// both `handle_key` and `handle_paste` dispatch on it via an *exhaustive*
/// match, so the two input kinds cannot drift: adding a variant is a build
/// error until both handle it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum InputSink {
    // ── modal sinks: eat ALL input, regardless of focus / meta-chord ──
    /// `F` fuzzy-finder picker is open (type-to-filter).
    FindPicker,
    /// A `!` capture child is running — forward input to its pty.
    Capture,
    /// A top-overlay subprocess has exited and is held awaiting any input
    /// to dismiss it.
    OverlayDismiss,
    /// Quick-select label overlay is open.
    QuickSelect,
    /// Harpoon menu is open.
    Harpoon,
    /// Agent image gallery popup is open.
    ImageGallery,
    /// Full-screen image overlay is up.
    ImageView,
    // ── the menu of an object, over whichever region owns the input ──
    /// An object's menu is open: it takes its arrows, `Enter` and `Esc`, and
    /// closes for any other key, which then routes as if it had not been open.
    Menu,
    // ── content sinks: the focused region owns the input ──
    /// In-app prompt is active (`Mode::Prompting`); the key feeds
    /// the prompt's line editor.
    Prompt,
    /// File-list normal mode; the key drives the chord resolver
    /// (motions, marks, picks, `:`, etc.).
    Resolver,
    /// In-app pager has focus; the key drives scroll / search /
    /// pager-specific bindings.
    PagerKey,
    /// `V` (top-overlay editor) or `;` (top-overlay foreground
    /// command) pty owns the keystroke — encode and forward.
    OverlayPty,
    /// Bottom pty pane has keyboard focus; encode and forward to
    /// the subprocess (claude / codex / agy / shell / …).
    BottomPane,
    /// Pane is in scrollback mode and a non-meta key drives the
    /// pane-scroll handler (j/k/G/etc.).
    PaneScroll,
    /// Exited pane tab — flash a hint, discard the key.
    PaneExitedFlash,
}

/// Pure snapshot of the App state bits the router needs. Built
/// from `&App` at call time. `Copy` so tests can construct one
/// directly without instantiating the whole App and can mutate
/// fields in update-syntax (`RouteSnapshot { foo: true, ..idle() }`).
#[derive(Debug, Clone, Copy)]
pub(super) struct RouteSnapshot {
    /// The transient modal overlay swallowing input, if any (the finder,
    /// a running capture, an overlay-dismiss hold, quick-select, harpoon).
    /// Decided by [`active_modal`] over the backing fields. Checked before
    /// the content layer.
    pub modal: Option<Modal>,
    /// `state.mode` is `Mode::Prompting(_)`.
    pub is_prompting: bool,
    /// The open prompt draws as a centred pop-up over everything (a consent,
    /// `PromptKind::draws_as_popup`), not on the prompt row.
    pub prompt_is_popup: bool,
    /// The open prompt is a question in front of a `!` command or its output,
    /// and takes what is typed now ([`App::question_over_a_capture`]).
    pub prompt_over_capture: bool,
    /// The authoritative focused region (`state.focus`, recomputed each loop
    /// top). Drives the overlay-pty arm (`Focus::Overlay`) and pane-focus
    /// (`Focus::Pane`); the `Pager`/`FileList` variants fall through to the
    /// `pager_mount` / resolver arms. Replaces the old `has_top_overlay` +
    /// `pane_focused` flags with one source of truth.
    pub focus: Focus,
    /// `view.pager`'s `Mount`, if any (top region: Overlay / TopPane). Kept
    /// separate from `focus`: a single `focus` value names only the focused
    /// region, but a `D` TopPane pager can be mounted *above* a focused bottom
    /// scrollback (the coexistence case), so the router still needs to know
    /// what's mounted up top regardless of focus.
    pub pager_mount: Option<Mount>,
    /// A bottom-region `^a v` scrollback (`view.scroll_pager`) is open.
    pub has_scroll_pager: bool,
    /// `App::pane_tabs.is_some()`.
    pub has_pane_tabs: bool,
    /// Active pane is in scrollback mode.
    pub pane_scrolling: bool,
    /// Active pane's subprocess has exited.
    pub pane_closed: bool,
    /// Chord resolver is mid-sequence (`^a` seen, waiting on
    /// second key — likewise for `m{a-z}`, `'{a-z}`, etc.).
    pub resolver_pending: bool,
    /// The right (`b`) column owns the keyboard **and hosts a live preview**
    /// (not a second commander). Non-meta keys then drive that preview pager;
    /// meta chords still escape to the resolver. A focused right *commander*
    /// leaves this `false` — its keys fall through to the resolver / file-list
    /// nav, which operate on the focused column via `cur()`.
    pub right_preview_focused: bool,
    /// An object's menu is open (`.`, `^a .`, a right-click). No chord is
    /// armed for it, so it is its own layer rather than `resolver_pending`.
    pub menu_open: bool,
    /// `[pane] ctrl_w_prefix`: whether `^w` is a pane prefix while the pane has
    /// the keyboard. False sends it to the pane's program; from any other
    /// region it arms the prefix regardless.
    pub ctrl_w_prefix: bool,
}

/// Decide where an input event goes. **Pure**, no mutation, no I/O.
///
/// A modal overlay (the finder, a running capture, a dismiss-awaiting
/// overlay, quick-select, harpoon) eats EVERY input kind regardless of
/// focus or meta-chord status, so those are checked first, in the same
/// precedence the historical `handle_key` pre-check ladder used. With no
/// modal active the content layer decides by focus + key-kind: a key may
/// be a meta-chord that escapes to the resolver, but a paste is always
/// content (`is_meta == false`) so it lands wherever a non-meta key would.
///
/// One invariant cuts across the content arms: **an open prompt wins.** A
/// prompt is the file-list area's active region, so every non-meta arm the
/// editor, a `D` pager, the bottom pane, its scrollback or the split's
/// preview would otherwise own (1, 2, 2b, 3, 4, 5, 5b) falls through to the
/// Prompt arm while one is open. Without it, a prompt opened from any of
/// them (`^a x`, `^a c`, the leader's `^a Space n`, or one a script raises)
/// is shadowed and unanswerable, and its answer is typed into whatever had
/// the keyboard. Over the editor and a `D` pager the prompt row moves where
/// it shows (`displaced_prompt_row`), and an exited editor's dismiss hold
/// waits for the prompt to close. The modal pager is the one exception, as a
/// full-frame modal: a prompt-row prompt raised under it waits until it
/// closes, and only a consent, drawn as a pop-up over it, takes the keys.
///
/// A question over a `!` command, live or ended, takes them too once a frame
/// has shown it (`prompt_over_capture`, #2780): the command could hold the
/// screen for as long as it runs. What is typed before that is the command's,
/// as is all that is typed once the question is answered.
pub(super) const fn route_input(snap: RouteSnapshot, kind: InputKind) -> InputSink {
    // Modal layer — a single typed value (precedence decided by `active_modal`)
    // maps straight to its sink. Eats every input kind before the content layer.
    match snap.modal {
        Some(Modal::ImageView) => return InputSink::ImageView,
        Some(Modal::FindPicker) => return InputSink::FindPicker,
        // A live capture's menu is drawn over it, so the menu hears the keys
        // first; the ones it doesn't take reach the capture once it closes.
        Some(Modal::Capture) if !snap.menu_open && !snap.prompt_over_capture => {
            return InputSink::Capture;
        }
        Some(Modal::OverlayDismiss)
            if !snap.is_prompting && !matches!(snap.pager_mount, Some(Mount::Overlay)) =>
        {
            return InputSink::OverlayDismiss;
        }
        Some(Modal::QuickSelect) => return InputSink::QuickSelect,
        Some(Modal::Harpoon) => return InputSink::Harpoon,
        Some(Modal::ImageGallery) => return InputSink::ImageGallery,
        Some(Modal::Capture | Modal::OverlayDismiss) | None => {}
    }

    // An object's menu is drawn over every region, so it hears the keys before
    // the region that owns them; the keys it doesn't take go on to that region
    // once it has closed.
    if snap.menu_open {
        return InputSink::Menu;
    }

    // Content layer.
    let pane_focused = matches!(snap.focus, Focus::Pane);
    let is_meta = match kind {
        InputKind::Key(key) => super::util::is_spyc_meta_when_pane_focused(
            key,
            snap.resolver_pending,
            snap.ctrl_w_prefix || !pane_focused,
        ),
        InputKind::Paste => false,
    };
    let bottom_owns = snap.has_pane_tabs && pane_focused;

    // 1. Top-overlay pty (V editor, ; command). `Focus::Overlay` already means
    //    the overlay is alive AND neither the pane nor a pager is focused (a
    //    `^a-j` into claude makes focus `Pane` instead, so the keystroke flows
    //    to the bottom pane below). Meta chords still escape, an open prompt
    //    takes the keys, and so does a modal pager drawn over the editor, even
    //    before the loop top has derived the focus again.
    if matches!(snap.focus, Focus::Overlay)
        && !matches!(snap.pager_mount, Some(Mount::Overlay))
        && !is_meta
        && !snap.is_prompting
    {
        return InputSink::OverlayPty;
    }

    // 2. Top-region pager (`view.pager`: Overlay or TopPane). Overlay is
    //    modal and always eats keys. A TopPane pager (`D`) coexists with the
    //    bottom: it yields non-meta keys to the bottom pane/scrollback when the
    //    bottom is focused (`bottom_typing`), meta chords always escape to the
    //    resolver, and an open prompt takes the keys (`prompt_over`). Over the
    //    modal Overlay only a consent's pop-up does: a prompt-row prompt waits
    //    for it to close.
    //    `active_pager_mut!` resolves `PagerKey` to this pager (the top is
    //    focused, or it's a modal Overlay).
    // `pager_mount` is already the FOCUSED column's pager (a `D` in the other
    // column reads `None`), so a column-scoped pager only reaches here while its
    // column is focused — the other column's keys fall through to its list.
    if let Some(mount) = snap.pager_mount {
        let bottom_typing = matches!(mount, Mount::TopPane) && bottom_owns && !is_meta;
        let escape_meta = matches!(mount, Mount::TopPane) && is_meta;
        let prompt_over = snap.is_prompting
            && (matches!(mount, Mount::TopPane) || snap.prompt_is_popup)
            || snap.prompt_over_capture;
        if !(bottom_typing || escape_meta || prompt_over) {
            return InputSink::PagerKey;
        }
        // else fall through to the scrollback / bottom-pane / resolver arms.
    }

    // 2b. Bottom-region scrollback (`view.scroll_pager`, `^a v`). Owns non-meta
    //     keys while the bottom pane is focused — coexisting with a top-region
    //     pager above (the symmetric half of `bottom_typing`). `active_pager_mut!`
    //     resolves `PagerKey` to the scrollback because the pane is focused.
    //     With the top focused instead, keys fall through to the file list so
    //     j/k navigate it while the scrollback stays visible (`^a-k` workflow);
    //     meta chords always escape.
    if snap.has_scroll_pager && bottom_owns && !is_meta && !snap.is_prompting {
        return InputSink::PagerKey;
    }

    // 3. Pane scrollback mode. Non-meta keys with the pane focused
    //    drive the scroll handler; meta keys escape to the resolver
    //    so pane commands (`^a-x`, focus switch) still work.
    if snap.has_pane_tabs && snap.pane_scrolling && pane_focused && !is_meta && !snap.is_prompting {
        return InputSink::PaneScroll;
    }

    // 4. Exited pane tab. Non-meta keys flash a hint and are
    //    discarded; only meta chords (`^a-R`, `^a-x`, …) reach the
    //    resolver. Closes the v1.50.28 race where `^a` itself
    //    silently dropped the tab.
    if snap.has_pane_tabs && pane_focused && snap.pane_closed && !is_meta && !snap.is_prompting {
        return InputSink::PaneExitedFlash;
    }

    // 5. Bottom pane forward — pty has focus, non-meta, and we're
    //    not in a prompt (typed prompt text doesn't leak into the
    //    pane).
    if bottom_owns && !is_meta && !snap.is_prompting {
        return InputSink::BottomPane;
    }

    // 5b. Right column of a vertical split, hosting a *preview*. When the
    //     file-pane row is focused and the `b` preview is active, non-meta keys
    //     drive its preview pager (`active_pager_mut!` resolves `PagerKey` to
    //     `view.right_pager`); meta chords escape to the resolver, and an open
    //     prompt still wins. A right *commander* sets this false and falls
    //     through to the resolver (arm 7), where nav drives `cur()`.
    if snap.right_preview_focused && !is_meta && !snap.is_prompting {
        return InputSink::PagerKey;
    }

    // 6. Prompt — file-list area is the active region; a prompt is
    //    up so feed the line editor.
    if snap.is_prompting {
        return InputSink::Prompt;
    }

    // 7. Default: chord resolver / file-list navigation.
    InputSink::Resolver
}

impl App {
    /// Build the routing snapshot used by `route::route_input`.
    /// Pure read of the fields the router cares about.
    pub(super) fn route_snapshot(&self) -> RouteSnapshot {
        RouteSnapshot {
            modal: active_modal(ModalSnapshot {
                has_find_picker: self.runtime.find_picker.is_some(),
                has_capture: self.runtime.pending_capture.is_some(),
                overlay_awaiting_dismiss: self.view.project().overlay_awaiting_dismiss,
                has_quick_select: self.view.quick_select.is_some(),
                has_harpoon: self.view.harpoon_menu.is_some(),
                has_image_gallery: self.view.image_gallery.is_some(),
                has_image_view: self.view.image_view.is_some(),
            }),
            is_prompting: matches!(self.state.mode, Mode::Prompting(_)),
            prompt_is_popup: matches!(&self.state.mode, Mode::Prompting(p) if p.kind.draws_as_popup()),
            prompt_over_capture: self.question_over_a_capture(self.view.last_keys.before),
            // The authoritative focus, recomputed at the loop top before this
            // read. Subsumes the old `has_top_overlay` + `pane_focused` reads.
            focus: self.state.active_project().focus,
            // The focused column's top pager (a full-frame modal regardless of
            // column, else `b`'s `D` pager / `a`'s pager). A column-scoped `D` in
            // the OTHER column reads `None` here, so its keys go to the focused
            // column's list — it keeps rendering beside it.
            pager_mount: self.focused_top_pager_mount(),
            has_scroll_pager: self.view.project().scroll_pager.is_some(),
            has_pane_tabs: self.runtime.project().pane_tabs.is_some(),
            // Read from the Model snapshot (refreshed at loop-top), not the
            // live host — decouples routing from Runtime.
            pane_scrolling: self.state.active_project().pane.pane_snapshot.is_scrolling,
            pane_closed: self.state.active_project().pane.pane_snapshot.is_closed,
            resolver_pending: self.state.resolver.is_pending(),
            // Preview-only: a focused right *commander* (state.right) routes
            // through the resolver/file-list nav instead (driving `cur()`).
            right_preview_focused: self.right_column_focused()
                && self.view.project().right_pager.is_some(),
            menu_open: self.menu_is_open(),
            ctrl_w_prefix: self.state.active_project().config.pane.ctrl_w_prefix,
        }
    }

    /// Whether a `!` command, or the output of one that has ended, is in front.
    pub(super) fn capture_is_in_front(&self) -> bool {
        let pager = self.view.project().pager.as_ref();
        self.runtime.pending_capture.is_some() || pager.is_some_and(|view| view.capture.is_some())
    }

    /// Whether the question up is over a `!` command and takes what is typed
    /// now, `before` being the key typed before it: only once a frame has shown
    /// it, so what was meant for the command answers nothing.
    pub(super) fn question_over_a_capture(&self, before: Option<TypedKey>) -> bool {
        let Mode::Prompting(prompt) = &self.state.mode else {
            return false;
        };
        let handled = self.runtime.inputs_handled;
        self.capture_is_in_front() && prompt.answered_by.takes_over_another(handled, before)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    /// Snapshot with every flag at its quiescent default.
    fn idle() -> RouteSnapshot {
        RouteSnapshot {
            modal: None,
            is_prompting: false,
            prompt_is_popup: false,
            prompt_over_capture: false,
            focus: Focus::FileList,
            pager_mount: None,
            has_scroll_pager: false,
            has_pane_tabs: false,
            pane_scrolling: false,
            pane_closed: false,
            resolver_pending: false,
            right_preview_focused: false,
            menu_open: false,
            ctrl_w_prefix: true,
        }
    }

    /// Test shim: the historical key-only router. Lets the regression
    /// matrix below stay verbatim while production routes both kinds
    /// through `route_input`.
    fn route_key(snap: RouteSnapshot, key: KeyEvent) -> InputSink {
        route_input(snap, InputKind::Key(key))
    }

    fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    // ── happy paths ───────────────────────────────────────────────

    #[test]
    fn default_routes_to_resolver() {
        assert_eq!(route_key(idle(), key('j')), InputSink::Resolver);
    }

    #[test]
    fn prompting_routes_to_prompt() {
        let snap = RouteSnapshot {
            is_prompting: true,
            ..idle()
        };
        assert_eq!(route_key(snap, key('a')), InputSink::Prompt);
    }

    #[test]
    fn focused_pane_routes_to_bottom_pane() {
        let snap = RouteSnapshot {
            has_pane_tabs: true,
            focus: Focus::Pane,
            ..idle()
        };
        assert_eq!(route_key(snap, key('q')), InputSink::BottomPane);
    }

    #[test]
    fn focused_pane_meta_routes_to_resolver_for_chord() {
        // ^a is the chord prefix; even though the pane is focused,
        // it must reach the resolver to start the chord.
        let snap = RouteSnapshot {
            has_pane_tabs: true,
            focus: Focus::Pane,
            ..idle()
        };
        assert_eq!(route_key(snap, ctrl('a')), InputSink::Resolver);
    }

    #[test]
    fn resolver_pending_continuation_treated_as_meta() {
        // After `^a`, `j` arrives — must reach the resolver to
        // complete the chord, not be forwarded to the pane.
        let snap = RouteSnapshot {
            has_pane_tabs: true,
            focus: Focus::Pane,
            resolver_pending: true,
            ..idle()
        };
        assert_eq!(route_key(snap, key('j')), InputSink::Resolver);
    }

    /// `[pane] ctrl_w_prefix = false` frees `^w` only where the pane has the
    /// keyboard: there it is the program's, and everywhere else it arms the
    /// pane prefix, as `^a` does everywhere. On, `^w` is the prefix in the pane
    /// too.
    #[test]
    fn ctrl_w_prefix_off_frees_ctrl_w_only_in_the_focused_pane() {
        let with = |ctrl_w_prefix, focus, pager_mount| RouteSnapshot {
            has_pane_tabs: true,
            focus,
            pager_mount,
            ctrl_w_prefix,
            ..idle()
        };
        assert_eq!(
            route_key(with(false, Focus::Pane, None), ctrl('w')),
            InputSink::BottomPane
        );
        assert_eq!(
            route_key(with(true, Focus::Pane, None), ctrl('w')),
            InputSink::Resolver
        );
        assert_eq!(
            route_key(with(false, Focus::Pane, None), ctrl('a')),
            InputSink::Resolver
        );
        let armed = RouteSnapshot {
            resolver_pending: true,
            ..with(false, Focus::Pane, None)
        };
        assert_eq!(
            route_key(armed, ctrl('w')),
            InputSink::Resolver,
            "`^a ^w` is still the chord's"
        );
        for (focus, mount) in [
            (Focus::FileList, None),
            (Focus::Overlay, None),
            (Focus::Pager(Mount::TopPane), Some(Mount::TopPane)),
        ] {
            assert_eq!(
                route_key(with(false, focus, mount), ctrl('w')),
                InputSink::Resolver,
                "{focus:?}"
            );
        }
    }

    /// `^\` reaches spyc from the focused pane as the byte 0x1c too, which
    /// crossterm reads as Ctrl+4 (#2466).
    #[test]
    fn ctrl_backslash_leaves_the_focused_pane_however_it_is_sent() {
        let snap = RouteSnapshot {
            has_pane_tabs: true,
            focus: Focus::Pane,
            ..idle()
        };
        for sent in ['\\', '4'] {
            assert_eq!(route_key(snap, ctrl(sent)), InputSink::Resolver, "{sent}");
        }
    }

    // ── pager: overlay mount eats everything ──────────────────────

    #[test]
    fn overlay_pager_eats_all_keys() {
        let snap = RouteSnapshot {
            pager_mount: Some(Mount::Overlay),
            ..idle()
        };
        assert_eq!(route_key(snap, key('j')), InputSink::PagerKey);
        assert_eq!(route_key(snap, ctrl('a')), InputSink::PagerKey);
    }

    // ── regression: TopPane pager + meta chord (#78) ──────────────

    #[test]
    fn top_pane_pager_meta_escapes_to_resolver() {
        // D opens an in-app pager in the top slot with a bottom pane
        // visible. `^a` must reach the resolver so `^a-j` works.
        let snap = RouteSnapshot {
            pager_mount: Some(Mount::TopPane),
            has_pane_tabs: true,
            focus: Focus::Pager(Mount::TopPane), // pager has focus
            ..idle()
        };
        assert_eq!(route_key(snap, ctrl('a')), InputSink::Resolver);
    }

    #[test]
    fn top_pane_pager_non_meta_with_pager_focus_goes_to_pager() {
        let snap = RouteSnapshot {
            pager_mount: Some(Mount::TopPane),
            has_pane_tabs: true,
            focus: Focus::Pager(Mount::TopPane),
            ..idle()
        };
        assert_eq!(route_key(snap, key('j')), InputSink::PagerKey);
    }

    #[test]
    fn top_pane_pager_with_bottom_focus_routes_typing_to_pane() {
        // D pager up, but the user has focused claude with `^a-j`.
        // Non-meta keys should flow to claude, not the pager.
        let snap = RouteSnapshot {
            pager_mount: Some(Mount::TopPane),
            has_pane_tabs: true,
            focus: Focus::Pane,
            ..idle()
        };
        assert_eq!(route_key(snap, key('q')), InputSink::BottomPane);
        // And `^a-k` still works to switch focus back.
        assert_eq!(route_key(snap, ctrl('a')), InputSink::Resolver);
    }

    // ── regression: LowerPane pager + meta chord (#80) ────────────

    #[test]
    fn lower_pane_pager_meta_escapes_to_resolver() {
        // ^a-v opens the pane-scrollback pager in the lower slot.
        // `^a-k` must reach the resolver so the user can focus the
        // file list.
        let snap = RouteSnapshot {
            has_scroll_pager: true,
            has_pane_tabs: true,
            focus: Focus::Pane,   // pane is the underlying owner
            pane_scrolling: true, // entered scroll mode
            ..idle()
        };
        assert_eq!(route_key(snap, ctrl('a')), InputSink::Resolver);
    }

    #[test]
    fn lower_pane_pager_non_meta_with_pane_focus_goes_to_pager() {
        // LowerPane visually replaces the bottom pty; non-meta keys
        // (scroll, search, etc.) belong to the pager when the bottom
        // surface is focused.
        let snap = RouteSnapshot {
            has_scroll_pager: true,
            has_pane_tabs: true,
            focus: Focus::Pane,
            ..idle()
        };
        assert_eq!(route_key(snap, key('j')), InputSink::PagerKey);
        assert_eq!(route_key(snap, key('/')), InputSink::PagerKey);
    }

    #[test]
    fn lower_pane_pager_non_meta_with_top_focus_flows_to_top() {
        // After `^a-k` from a `^a-v` scrollback pager, focus is on
        // the file list while the pager stays open. Non-meta keys
        // should now navigate the file list, not the scrollback —
        // symmetric to how a TopPane pager lets keys through to the
        // bottom pty when the bottom is focused.
        let snap = RouteSnapshot {
            has_scroll_pager: true,
            has_pane_tabs: true,
            focus: Focus::FileList, // ^a-k flipped focus to the file list
            ..idle()
        };
        assert_eq!(route_key(snap, key('j')), InputSink::Resolver);
        assert_eq!(route_key(snap, key('k')), InputSink::Resolver);
        // Meta keys still reach the resolver too.
        assert_eq!(route_key(snap, ctrl('a')), InputSink::Resolver);
    }

    /// Coexistence: a `D` TopPane pager up top AND a `^a v` scrollback below at
    /// the same time (the two-slot fix). Non-meta keys route to a pager either
    /// way — `active_pager_mut!` picks the focused region's pager — so neither
    /// evicts the other. Meta chords escape to the resolver.
    #[test]
    fn top_pager_and_scrollback_coexist_route_by_focus() {
        let bottom = RouteSnapshot {
            pager_mount: Some(Mount::TopPane),
            has_scroll_pager: true,
            has_pane_tabs: true,
            focus: Focus::Pane, // bottom scrollback owns input
            ..idle()
        };
        assert_eq!(route_key(bottom, key('j')), InputSink::PagerKey);
        assert_eq!(route_key(bottom, ctrl('a')), InputSink::Resolver);

        let top = RouteSnapshot {
            focus: Focus::Pager(Mount::TopPane), // top `D` pager owns input
            ..bottom
        };
        assert_eq!(route_key(top, key('j')), InputSink::PagerKey);
        assert_eq!(route_key(top, ctrl('a')), InputSink::Resolver);
    }

    // ── regression: V/D top_overlay + paste / chord (#75 + V) ─────

    #[test]
    fn top_overlay_keeps_non_meta_when_bottom_not_focused() {
        // V editor is open; user types into it (j key, no chord).
        // Goes to the overlay pty, NOT the bottom pane.
        let snap = RouteSnapshot {
            focus: Focus::Overlay,
            has_pane_tabs: true,
            ..idle()
        };
        assert_eq!(route_key(snap, key('j')), InputSink::OverlayPty);
    }

    #[test]
    fn top_overlay_meta_chord_escapes_to_resolver() {
        // V editor is open; user wants to focus claude with `^a-j`.
        let snap = RouteSnapshot {
            focus: Focus::Overlay,
            has_pane_tabs: true,
            ..idle()
        };
        assert_eq!(route_key(snap, ctrl('a')), InputSink::Resolver);
    }

    #[test]
    fn top_overlay_with_bottom_focus_routes_typing_to_pane() {
        // V editor up, but user focused claude (focus == Pane). Typing goes to
        // claude — the overlay's presence no longer matters to routing once
        // focus is on the pane.
        let snap = RouteSnapshot {
            has_pane_tabs: true,
            focus: Focus::Pane,
            ..idle()
        };
        assert_eq!(route_key(snap, key('q')), InputSink::BottomPane);
    }

    // ── regression: exited tab + non-meta key (#81) ───────────────

    #[test]
    fn exited_pane_non_meta_flashes() {
        let snap = RouteSnapshot {
            has_pane_tabs: true,
            focus: Focus::Pane,
            pane_closed: true,
            ..idle()
        };
        assert_eq!(route_key(snap, key('j')), InputSink::PaneExitedFlash);
        assert_eq!(
            route_key(snap, KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            InputSink::PaneExitedFlash,
        );
    }

    #[test]
    fn exited_pane_meta_chord_reaches_resolver() {
        // `^a-R` and `^a-x` must work on an exited tab.
        let snap = RouteSnapshot {
            has_pane_tabs: true,
            focus: Focus::Pane,
            pane_closed: true,
            ..idle()
        };
        assert_eq!(route_key(snap, ctrl('a')), InputSink::Resolver);
    }

    // ── pane scroll mode ──────────────────────────────────────────

    #[test]
    fn pane_scroll_eats_non_meta_keys() {
        let snap = RouteSnapshot {
            has_pane_tabs: true,
            focus: Focus::Pane,
            pane_scrolling: true,
            ..idle()
        };
        assert_eq!(route_key(snap, key('j')), InputSink::PaneScroll);
        assert_eq!(route_key(snap, key('G')), InputSink::PaneScroll);
    }

    #[test]
    fn pane_scroll_meta_chord_escapes() {
        let snap = RouteSnapshot {
            has_pane_tabs: true,
            focus: Focus::Pane,
            pane_scrolling: true,
            ..idle()
        };
        assert_eq!(route_key(snap, ctrl('a')), InputSink::Resolver);
    }

    // ── prompts win over panes ────────────────────────────────────

    #[test]
    fn prompt_wins_over_focused_pane() {
        // User opened `:` while in the pane. Pane should NOT receive
        // keys — they go to the prompt.
        let snap = RouteSnapshot {
            is_prompting: true,
            has_pane_tabs: true,
            focus: Focus::Pane,
            ..idle()
        };
        assert_eq!(route_key(snap, key('q')), InputSink::Prompt);
    }

    #[test]
    fn prompt_wins_over_exited_pane() {
        // A prompt opened while focus is still on a pane that has exited:
        // arm 4 (PaneExitedFlash) used to swallow every y/n/Enter/Esc,
        // making the prompt unanswerable.
        let snap = RouteSnapshot {
            is_prompting: true,
            has_pane_tabs: true,
            focus: Focus::Pane,
            pane_closed: true,
            ..idle()
        };
        for c in ['y', 'n'] {
            assert_eq!(route_key(snap, key(c)), InputSink::Prompt);
        }
        assert_eq!(
            route_key(snap, KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            InputSink::Prompt
        );
    }

    #[test]
    fn prompt_wins_over_pane_scrollback() {
        // A prompt opened via a `^a` chord while the pane is in scroll mode
        // must capture the typed text, not feed it to the scroll handler.
        let snap = RouteSnapshot {
            is_prompting: true,
            has_pane_tabs: true,
            focus: Focus::Pane,
            pane_scrolling: true,
            ..idle()
        };
        assert_eq!(route_key(snap, key('g')), InputSink::Prompt);
    }

    #[test]
    fn prompt_wins_over_scroll_pager() {
        // Likewise with a `^a v` scrollback pager open over the focused pane.
        let snap = RouteSnapshot {
            is_prompting: true,
            has_pane_tabs: true,
            focus: Focus::Pane,
            has_scroll_pager: true,
            ..idle()
        };
        assert_eq!(route_key(snap, key('g')), InputSink::Prompt);
    }

    // A prompt opened over a full-screen editor or a `D` pager is drawn where
    // the user sees it (the pane's tab bar, the row below a split's columns,
    // or a consent's pop-up), so it takes the keys: answering it must not type
    // into the editor or move the pager.
    #[test]
    fn prompt_wins_over_the_editor_overlay() {
        let snap = RouteSnapshot {
            is_prompting: true,
            focus: Focus::Overlay,
            ..idle()
        };
        for c in ['y', 'n'] {
            assert_eq!(route_key(snap, key(c)), InputSink::Prompt);
        }
        assert_eq!(
            route_key(snap, KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            InputSink::Prompt
        );
        assert_eq!(route_input(snap, InputKind::Paste), InputSink::Prompt);
    }

    #[test]
    fn prompt_wins_over_a_top_pane_pager() {
        let snap = RouteSnapshot {
            is_prompting: true,
            focus: Focus::Pager(Mount::TopPane),
            pager_mount: Some(Mount::TopPane),
            ..idle()
        };
        for c in ['y', 'q', 'j'] {
            assert_eq!(route_key(snap, key(c)), InputSink::Prompt);
        }
        assert_eq!(route_input(snap, InputKind::Paste), InputSink::Prompt);
    }

    // The modal pager is a full-frame modal, so a prompt-row prompt raised
    // under it (a Lua script's "keep waiting?") waits until it closes, and the
    // pager keeps its keys; from the editor, too. A consent draws as a pop-up
    // over it, so that takes them.
    #[test]
    fn a_modal_pager_keeps_its_keys_over_a_prompt() {
        let snap = RouteSnapshot {
            is_prompting: true,
            focus: Focus::Pager(Mount::Overlay),
            pager_mount: Some(Mount::Overlay),
            ..idle()
        };
        assert_eq!(route_key(snap, key('q')), InputSink::PagerKey);
        let from_the_editor = RouteSnapshot {
            focus: Focus::Overlay,
            ..snap
        };
        assert_eq!(route_key(from_the_editor, key('q')), InputSink::PagerKey);
        let popup = RouteSnapshot {
            prompt_is_popup: true,
            ..snap
        };
        assert_eq!(route_key(popup, key('y')), InputSink::Prompt);
    }

    // A meta chord over a `D` pager with a prompt open reaches the prompt,
    // which takes `^C` / `^a` as its own, not the resolver.
    #[test]
    fn a_meta_key_over_a_d_pager_reaches_an_open_prompt() {
        let snap = RouteSnapshot {
            is_prompting: true,
            focus: Focus::Pager(Mount::TopPane),
            pager_mount: Some(Mount::TopPane),
            ..idle()
        };
        assert_eq!(route_key(snap, ctrl('a')), InputSink::Prompt);
    }

    // An exited editor's "press any key" hold waits while a prompt is open
    // over it: the typed key is the prompt's, and the hold takes the next key
    // once the prompt closes.
    #[test]
    fn an_exited_editors_dismiss_hold_yields_to_an_open_prompt() {
        let hold = RouteSnapshot {
            modal: Some(Modal::OverlayDismiss),
            focus: Focus::Overlay,
            ..idle()
        };
        assert_eq!(route_key(hold, key('z')), InputSink::OverlayDismiss);
        let prompting = RouteSnapshot {
            is_prompting: true,
            ..hold
        };
        assert_eq!(route_key(prompting, key('z')), InputSink::Prompt);
    }

    // A modal pager drawn over the editor has the keys, even while the focus
    // still names the editor, and an exited command's "press any key" hold
    // under it waits until it closes.
    #[test]
    fn a_modal_pager_over_the_editor_takes_the_keys() {
        let over = RouteSnapshot {
            focus: Focus::Overlay,
            pager_mount: Some(Mount::Overlay),
            ..idle()
        };
        assert_eq!(route_key(over, key('j')), InputSink::PagerKey);
        assert_eq!(route_input(over, InputKind::Paste), InputSink::PagerKey);
        let held = RouteSnapshot {
            modal: Some(Modal::OverlayDismiss),
            focus: Focus::Pager(Mount::Overlay),
            ..over
        };
        assert_eq!(route_key(held, key('j')), InputSink::PagerKey);
    }

    // A `Mount::Overlay` pager eats keys REGARDLESS of pane focus — both a
    // normal key and a meta chord go to the pager even with `focus == Pane`.
    // The modal Overlay pager is routed via `pager_mount` (focus-independent),
    // so it owns input whatever the focused region; this pins that.
    #[test]
    fn overlay_pager_eats_all_keys_even_with_pane_focus() {
        let snap = RouteSnapshot {
            pager_mount: Some(Mount::Overlay),
            has_pane_tabs: true,
            focus: Focus::Pane,
            ..idle()
        };
        assert_eq!(route_key(snap, key('j')), InputSink::PagerKey);
        assert_eq!(route_key(snap, ctrl('a')), InputSink::PagerKey);
    }

    // ── modal layer: eats every kind, regardless of focus / meta ──────
    //
    // A modal overlay swallows ALL input — including meta chords — and
    // takes precedence over the content layer. Each modal flag routes a
    // plain key, a `^a` meta chord, AND a paste to its sink, even with a
    // focused pane present.

    // Each modal maps to its sink and eats a plain key, a `^a` meta chord, AND
    // a paste — even with a focused pane present. (The finder/capture/etc.
    // PRECEDENCE among simultaneously-set modals lives in `modal::active_modal`
    // and is table-tested there; `RouteSnapshot.modal` carries the single
    // decided value.)

    #[test]
    fn find_picker_eats_all_input() {
        let snap = RouteSnapshot {
            modal: Some(Modal::FindPicker),
            has_pane_tabs: true,
            focus: Focus::Pane,
            ..idle()
        };
        assert_eq!(route_key(snap, key('j')), InputSink::FindPicker);
        assert_eq!(route_key(snap, ctrl('a')), InputSink::FindPicker);
        assert_eq!(route_input(snap, InputKind::Paste), InputSink::FindPicker);
    }

    #[test]
    fn capture_eats_all_input() {
        let snap = RouteSnapshot {
            modal: Some(Modal::Capture),
            has_pane_tabs: true,
            focus: Focus::Pane,
            ..idle()
        };
        assert_eq!(route_key(snap, key('j')), InputSink::Capture);
        assert_eq!(route_key(snap, ctrl('a')), InputSink::Capture);
        assert_eq!(route_input(snap, InputKind::Paste), InputSink::Capture);
    }

    #[test]
    fn overlay_dismiss_eats_all_input() {
        let snap = RouteSnapshot {
            modal: Some(Modal::OverlayDismiss),
            ..idle()
        };
        assert_eq!(route_key(snap, key('j')), InputSink::OverlayDismiss);
        assert_eq!(route_key(snap, ctrl('a')), InputSink::OverlayDismiss);
        assert_eq!(
            route_input(snap, InputKind::Paste),
            InputSink::OverlayDismiss
        );
    }

    #[test]
    fn quick_select_eats_all_input() {
        let snap = RouteSnapshot {
            modal: Some(Modal::QuickSelect),
            has_pane_tabs: true,
            focus: Focus::Pane,
            ..idle()
        };
        assert_eq!(route_key(snap, key('a')), InputSink::QuickSelect);
        assert_eq!(route_key(snap, ctrl('a')), InputSink::QuickSelect);
        assert_eq!(route_input(snap, InputKind::Paste), InputSink::QuickSelect);
    }

    #[test]
    fn harpoon_eats_all_input() {
        let snap = RouteSnapshot {
            modal: Some(Modal::Harpoon),
            ..idle()
        };
        assert_eq!(route_key(snap, key('1')), InputSink::Harpoon);
        assert_eq!(route_key(snap, ctrl('a')), InputSink::Harpoon);
        assert_eq!(route_input(snap, InputKind::Paste), InputSink::Harpoon);
    }

    // ── regression: the full-screen image overlay was undismissable ──
    //
    // The reported symptom: previewing a pasted image left the overlay stuck —
    // `q`/`Esc` did nothing. The overlay is the LAST surface drawn, but it was
    // only consulted inside `handle_pager_key`, so it received keys solely when
    // a pager happened to be open. With the pane focused (the normal case when
    // opening it from `^a g`) routing sent every key to the child instead, and
    // nothing could dismiss it. These pin the modal layer as the authority.

    #[test]
    fn the_image_overlay_owns_input_with_the_pane_focused() {
        let snap = RouteSnapshot {
            modal: Some(Modal::ImageView),
            has_pane_tabs: true,
            focus: Focus::Pane,
            ..idle()
        };
        // The exact stuck keys, plus a meta chord and a paste.
        assert_eq!(route_key(snap, key('q')), InputSink::ImageView);
        assert_eq!(route_key(snap, ctrl('a')), InputSink::ImageView);
        assert_eq!(route_input(snap, InputKind::Paste), InputSink::ImageView);
    }

    /// Opened from the file list (`Enter` on a PNG) — no pager, list focus.
    #[test]
    fn the_image_overlay_owns_input_with_the_list_focused() {
        let snap = RouteSnapshot {
            modal: Some(Modal::ImageView),
            has_pane_tabs: true,
            focus: Focus::FileList,
            ..idle()
        };
        assert_eq!(route_key(snap, key('q')), InputSink::ImageView);
        assert_eq!(route_key(snap, key('j')), InputSink::ImageView);
    }

    // ── regression: paste into a pager's `/` search (#16) ─────────────
    //
    // The reported symptom: pasting while typing a `/` search in the pager
    // sent the text to the bottom pty instead of the search buffer. Routing
    // is what decides that, so these pin the sink — `PagerKey`, never
    // `BottomPane` — with pane tabs alive and reachable in every snapshot.
    // Where the text goes *inside* the pager is `handle_pager_paste`'s half.

    #[test]
    fn paste_into_focused_pager_never_reaches_bottom_pane() {
        // Every top-region mount a `/` search can run in, each focused.
        for mount in [Mount::Overlay, Mount::TopPane] {
            let snap = RouteSnapshot {
                pager_mount: Some(mount),
                has_pane_tabs: true,
                focus: Focus::Pager(mount),
                ..idle()
            };
            assert_eq!(
                route_input(snap, InputKind::Paste),
                InputSink::PagerKey,
                "paste with a focused {mount:?} pager must reach the pager"
            );
        }
    }

    #[test]
    fn paste_into_scrollback_pager_never_reaches_bottom_pane() {
        // `^a v` scrollback: the sharp case, because `focus` is still `Pane`
        // (the scrollback replaces the pty's draw, not its focus) — so the
        // pane-forward arm is one condition away, and the code once took it.
        // Searching that scrollback is the issue's own workflow.
        let snap = RouteSnapshot {
            has_scroll_pager: true,
            has_pane_tabs: true,
            focus: Focus::Pane,
            ..idle()
        };
        assert_eq!(route_input(snap, InputKind::Paste), InputSink::PagerKey);
    }

    #[test]
    fn paste_into_right_preview_pager_never_reaches_bottom_pane() {
        let snap = RouteSnapshot {
            right_preview_focused: true,
            has_pane_tabs: true,
            ..idle()
        };
        assert_eq!(route_input(snap, InputKind::Paste), InputSink::PagerKey);
    }

    /// The unifying invariant: a paste lands wherever a non-meta printable
    /// key would. Sweep a representative snapshot matrix and assert
    /// `route_input(snap, Paste) == route_input(snap, Key(non_meta))` for
    /// every combination — the executable form of "paste == content key", and
    /// the guard that keeps `handle_paste` and `handle_key` from drifting.
    #[test]
    fn paste_agrees_with_non_meta_key() {
        let modals = [
            None,
            Some(Modal::FindPicker),
            Some(Modal::Capture),
            Some(Modal::OverlayDismiss),
            Some(Modal::QuickSelect),
            Some(Modal::Harpoon),
        ];
        let mounts = [
            None,
            Some(Mount::Overlay),
            Some(Mount::TopPane),
            Some(Mount::LowerPane),
        ];
        let focuses = [
            Focus::FileList,
            Focus::Pane,
            Focus::Overlay,
            Focus::Pager(Mount::Overlay),
            Focus::Pager(Mount::TopPane),
            Focus::Pager(Mount::LowerPane),
        ];
        let plain = key('x'); // non-meta printable
        // Sweep each modal × focus × pager mount × every combination of the 8
        // remaining boolean bits (a flat bit-decode beats a deep `for` pyramid:
        // bit `i` of `bits` drives the i-th field). `resolver_pending` is held
        // false on purpose: with a chord pending, EVERY key (incl. `x`) is meta
        // and escapes to the resolver, while a paste is never meta — so "paste
        // == non-meta key" only holds when no chord pends.
        let on = |bits: u32, i: u32| bits & (1 << i) != 0;
        for &modal in &modals {
            for &focus in &focuses {
                for &pager_mount in &mounts {
                    for bits in 0..(1u32 << 8) {
                        let snap = RouteSnapshot {
                            modal,
                            is_prompting: on(bits, 0),
                            prompt_is_popup: on(bits, 6),
                            prompt_over_capture: on(bits, 0) && on(bits, 7),
                            focus,
                            pager_mount,
                            has_scroll_pager: on(bits, 1),
                            has_pane_tabs: on(bits, 2),
                            pane_scrolling: on(bits, 3),
                            pane_closed: on(bits, 4),
                            resolver_pending: false,
                            right_preview_focused: on(bits, 5),
                            menu_open: false,
                            ctrl_w_prefix: true,
                        };
                        assert_eq!(
                            route_input(snap, InputKind::Paste),
                            route_input(snap, InputKind::Key(plain)),
                            "paste must agree with a non-meta key for {snap:?}"
                        );
                    }
                }
            }
        }
    }

    /// A question over a `!` command takes every key once it may, whether the
    /// command runs or has left its output; until then the command has them.
    #[test]
    fn a_question_over_a_capture_takes_the_keys_once_it_may() {
        let live = RouteSnapshot {
            modal: Some(Modal::Capture),
            is_prompting: true,
            focus: Focus::Pager(Mount::Overlay),
            pager_mount: Some(Mount::Overlay),
            ..idle()
        };
        let ended = RouteSnapshot {
            modal: None,
            ..live
        };
        let menu = RouteSnapshot {
            prompt_over_capture: true,
            menu_open: true,
            ..live
        };
        for k in [key('y'), ctrl('c'), ctrl('a'), ctrl('z')] {
            assert_eq!(route_key(live, k), InputSink::Capture, "{k:?}");
            assert_eq!(route_key(ended, k), InputSink::PagerKey, "{k:?}");
            for snap in [live, ended] {
                let may = RouteSnapshot {
                    prompt_over_capture: true,
                    ..snap
                };
                assert_eq!(route_key(may, k), InputSink::Prompt, "{k:?}");
            }
            assert_eq!(route_key(menu, k), InputSink::Menu, "{k:?}");
        }
    }

    /// A live capture's menu is drawn over the capture, so it hears the keys
    /// before the command does; with no menu open, the command has them all.
    #[test]
    fn a_menu_over_a_live_capture_hears_the_keys_first() {
        let capture = RouteSnapshot {
            modal: Some(Modal::Capture),
            ..idle()
        };
        let menu = RouteSnapshot {
            menu_open: true,
            ..capture
        };
        for k in [
            key('j'),
            ctrl('z'),
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        ] {
            assert_eq!(route_key(capture, k), InputSink::Capture, "{k:?}");
            assert_eq!(route_key(menu, k), InputSink::Menu, "{k:?}");
        }
        for modal in [Modal::FindPicker, Modal::QuickSelect, Modal::Harpoon] {
            let other = RouteSnapshot {
                modal: Some(modal),
                menu_open: true,
                ..idle()
            };
            assert_ne!(route_key(other, key('j')), InputSink::Menu, "{modal:?}");
        }
    }
}
