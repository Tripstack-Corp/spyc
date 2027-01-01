//! Pure mouse routing decisions — the `Copy` snapshot, the pure fns, and the
//! types they speak in. Extracted verbatim from `mouse.rs` so the decision
//! layer can be read (and tested) without the impure `impl App` half.
//!
//! **Hit-test the pointer, not the keyboard focus.** This is the whole point of
//! a mouse: the wheel scrolls what the cursor is over, even when the keyboard
//! is somewhere else. So [`region_at`] resolves the pointer against the same
//! [`FrameLayout`] the renderer used, and [`route_mouse`] takes that region —
//! never `state.focus`.

use ratatui::layout::Rect;

use super::super::FrameLayout;
use super::super::modal::Modal;
use super::super::pager_handler::PagerSlot;
use super::PaneScrollStreak;
use crate::keymap::ProjectAction;
use crate::ui::pager::Mount;
use crate::ui::status_segments::StatusSegment;

/// Which frame region the pointer is over. Resolved from the pointer's
/// column/row against the live [`FrameLayout`], so it follows the cursor rather
/// than the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Region {
    /// The file list — the left column when a vertical split is open.
    List,
    /// The right column's content when a vertical split is open (`b` / the live
    /// preview).
    RightColumn,
    /// The bottom pty pane.
    Pane,
    /// The horizontal divider between list and pane (carries the tab bar).
    Divider,
    /// The prompt row (`:` line / shell prompt / flash).
    Prompt,
    /// The status bar.
    Status,
    /// The 1-column vertical separator between split columns.
    VDivider,
    /// The agent strip under the pane: text to select, never the child's input.
    AgentHud,
}

/// Where a mouse event is dispatched.
///
/// Deliberately smaller than the region set: several regions route to the same
/// sink, and a sink is "what to do", not "where the pointer was".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseSink {
    /// Drop the event. A modal owns the screen, the region isn't interactive, or
    /// the pane's child can't use it.
    Swallow,
    /// Move a file-list cursor. Carries the SIDE the pointer is over, because in a
    /// vsplit the wheel must scroll the column under the pointer without dragging
    /// keyboard focus to it — `cur()` would move the focused column instead.
    ///
    /// Not optional, and easy to mistake for one: wheel-over-list works today
    /// only because DEC 1007 has the *terminal* translate wheel into arrow keys.
    /// Enabling 1000 stops that translation, so without this sink turning capture
    /// on would trade a pane bug for a list bug.
    ListCursor(crate::app::state::Side),
    /// Scroll the pager under the pointer. Carries the SLOT rather than the mount:
    /// a mount can't tell `view.pager` from `view.right_pager`, and the wheel must
    /// scroll the pager the pointer is over, not the focused one.
    Pager(PagerSlot),
    /// Encode and forward to the pane's child (which requested mouse reporting).
    PaneForward,
    /// Send the child's own scroll keys, for an agent that doesn't speak mouse
    /// but does scroll on a keypress ([`crate::agent::AgentProfile::wheel_scroll`]).
    ///
    /// Distinct from [`Self::PaneForward`] because the wheel is being *translated*
    /// rather than delivered: only an agent with a hand-verified binding gets this,
    /// so the translation can't degenerate into the wheel-to-arrows history
    /// cycling that `[mouse] capture` exists to avoid.
    PaneScrollKeys,
    /// Scroll the history spyc itself captured for the pane, via `^a v`'s own
    /// pager ([`crate::app::App::wheel_into_pane_history`]).
    ///
    /// For a child that neither speaks mouse nor has a verified scroll key —
    /// claude in its default (inline) TUI mode, a plain shell. There is no
    /// third party to ask: inside a pane spyc IS the terminal, so the scrollback
    /// it captured is the only history the wheel can be asking for. Distinct
    /// from [`Self::PaneScrollKeys`], which drives a view the CHILD owns and
    /// spyc cannot see.
    PaneHistory,
    /// Give the keyboard to the pane AND forward the event to its child — the
    /// left-click-through contract. Both halves, in one variant, because a sink
    /// that only forwarded was how the focus half came to be silently missing
    /// while a test asserting the sink still passed.
    FocusAndForward,
    /// Give the keyboard to the region under the pointer.
    FocusRegion,
    /// Give the keyboard to the pager under the pointer AND anchor a text
    /// selection there.
    ///
    /// Both halves in one variant for the same reason [`Self::FocusAndForward`]
    /// carries both: #219 shipped a sink that did only the forwarding half while a
    /// test asserting the sink still passed. A press that anchored without focusing
    /// would leave the pager's own keys (`y`, Esc) going somewhere else.
    FocusAndSelect(PagerSlot),
    /// Give the keyboard to a file-list column AND anchor a row selection there.
    /// Both halves in one variant, for the reason [`Self::FocusAndForward`] documents.
    FocusAndSelectRows(crate::app::state::Side),
    /// Anchor a charwise selection on the single-line chrome surface under the
    /// pointer (status bar, pane divider/tab line).
    ///
    /// Replaces an earlier click-copies-the-whole-line: a bare click that silently
    /// took the entire line was surprising, and it couldn't copy just the one thing
    /// you wanted out of it — a session id, a branch name.
    SelectChrome,
    /// Switch to the 0-based pane tab the pointer is over.
    ///
    /// Beats [`Self::SelectChrome`] on the divider: the tab labels are the one
    /// part of that row that means "go here" rather than "here is some text",
    /// and a click on a tab reads as activation in every tabbed UI. The rest of
    /// the divider — the cwd tail, the empty tail past the last tab — stays
    /// selectable, so copying the path still works.
    PaneTab(usize),
    /// Do what the chord does that the divider names for the lines the active
    /// tab holds (`app::held_lines`): the pointer was on it.
    HeldLines(super::super::held_lines::HeldChord),
    /// Open the `:stderr` log: the pointer was on the status bar's `⚠N`.
    /// Beats [`Self::SelectChrome`] for the reason [`Self::PaneTab`] does.
    StderrLog,
    /// Answer the open confirm prompt with this key, as typing it does: the
    /// pointer was on its `y` or its `n`.
    Answer(crossterm::event::KeyCode),
    /// Go up this many levels from the focused column's directory, as `u` does
    /// that many times: the pointer was on that folder in the status bar's path.
    ClimbTo(usize),
    /// Pulse the border: a click answered nothing while a single-key confirm
    /// waits for its answer.
    NudgePrompt,
    /// Close the modal pager, as `q` does: a left click landed beside its box.
    /// The click does nothing else, so what is drawn beneath never hears it.
    ClosePager,
    /// Open the task viewer, as `gB` does: the pointer was on the background
    /// tasks' indicator. Beats [`Self::SelectChrome`] for the reason
    /// [`Self::PaneTab`] does.
    TaskViewer,
    /// Do what a project's key does: `Space N` for a project's label on the
    /// status bar, `Space j` for the collapsed count. Beats
    /// [`Self::SelectChrome`] for the reason [`Self::PaneTab`] does.
    Project(ProjectAction),
    /// Give the pane the keyboard: the pointer was on the status bar's agent
    /// segment, which names the pane's active tab.
    FocusPane,
    /// The pointer was on the status bar's session segment: a double-click opens
    /// the `:` line holding `name` and the session's name, as its menu's `:name`
    /// row does. One press is a press on the bar's text, as [`Self::SelectChrome`]:
    /// the segment is easy to hit by accident (#1680).
    NameSession,
    /// Give the keyboard to the pane AND anchor a spyc-side text selection over its
    /// visible grid — for a child that ignores mouse reports, so nothing else can
    /// do the selecting (codex's `^T` transcript, a plain shell).
    FocusAndSelectPane,
    /// Give the keyboard to the pane AND anchor a spyc-side selection, keeping
    /// the press: a drag selects, as [`Self::FocusAndSelectPane`] does, and a
    /// release where it began hands the press and release to the child as a
    /// click. For an agent that leaves its drags to spyc (#1098).
    FocusAndHoldPress,
    /// Open the image whose preview the pointer is on (`app::paste_preview`),
    /// as `Enter` in the gallery does.
    PastedImage,
    /// Paste the system clipboard wherever a paste would land.
    Paste,
    /// Open the leader menu: a right-click on no object.
    LeaderMenu,
    /// Open the menu of the object a right-click landed on.
    ContextMenu(MenuAt),
    /// Disarm the pending chord and close its popup, and nothing else.
    DismissChord,
    /// Fire entry `n` of the open which-key popup, as its key would.
    ChordRow(usize),
}

/// The object under a right-click that has a menu of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAt {
    /// The file row at this index of this column.
    Row(crate::app::state::Side, usize),
    /// The pane's body: the active tab.
    PaneBody,
    /// The label of the 0-based pane tab.
    Tab(usize),
    /// The pane divider off its tab labels: the tabs as a whole.
    Divider,
    /// The split's vertical divider.
    VDivider,
    /// The agent strip.
    AgentHud,
    /// The open pager in this slot: a live capture's, the task viewer, a
    /// scrollback or a `D` pager.
    Pager(PagerSlot),
    /// A status-bar segment with a menu: a project's label or the lone
    /// project's segment, the collapsed count, the git, agent or session
    /// segment.
    Status(StatusSegment),
    /// The background tasks' indicator: the divider's task tags, or the
    /// status bar's `bg:`.
    Tasks,
}

/// What the user did, reduced to the axis routing cares about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gesture {
    /// A wheel tick. Direction is the caller's business — routing is the same
    /// either way.
    Wheel,
    /// Left button pressed.
    Left,
    /// Middle button pressed.
    Middle,
    /// Right button pressed.
    Right,
}

/// The App-state bits the mouse decision reads. `Copy` so tests build one
/// inline, and so the decision provably can't touch anything else.
#[derive(Debug, Clone, Copy)]
pub struct MouseSnapshot {
    /// A transient modal that owns the screen, if any.
    pub modal: Option<Modal>,
    /// Where the pointer is — hit-tested via [`region_at`], NOT keyboard focus.
    pub region: Option<Region>,
    /// A pager mounted in the focused column, and where. Still needed for the
    /// leader-chord latch check, which is about the *modal* Overlay specifically.
    pub pager_mount: Option<Mount>,
    /// The pager painted under the pointer, if any — from [`App::pager_slot_at`].
    ///
    /// Takes precedence over `region` for the wheel and for left-press, because a
    /// pager is drawn OVER the layout: an `Overlay` covers the whole frame and a
    /// `^a v` scrollback covers the pane's rect, yet `region_at` reports
    /// `Region::Pane` for both (it tests `layout.pane` first). Without this the
    /// wheel scrolled the agent behind a full-screen pager and a left click was
    /// forwarded into it.
    pub covering_pager: Option<PagerSlot>,
    /// A modal pager is open and the pointer is outside its box, border and
    /// all — not merely off its text, as `covering_pager` answers.
    pub beside_modal_pager: bool,
    /// The pane's child requested mouse reporting (`mouse_protocol_mode != None`).
    /// When false, forwarding would type escape bytes into a prompt that never
    /// asked for them — the bracketed-paste bug (#170) in a new costume.
    pub pane_wants_mouse: bool,
    /// Ctrl+left press explicitly gives pane selection to spyc.
    pub force_pane_selection: bool,
    /// The pane's agent leaves its plain drags to spyc
    /// ([`crate::agent::AgentProfile::spyc_selects_drags`]).
    pub pane_selects_drags: bool,
    /// A prompt is open (`Mode::Prompting`) — the `:` line, search, a rename, or
    /// any single-key confirm.
    ///
    /// Not covered by `modal`: no prompt is a [`Modal`], they are all
    /// `Mode::Prompting`, which is exactly why omitting this was dangerous rather
    /// than merely untidy. See [`route_mouse`]'s prompt arm.
    pub is_prompting: bool,
    /// It is a question over a `!` command, which takes what is typed or
    /// clicked now ([`super::App::question_over_a_capture`]).
    pub prompt_over_capture: bool,
    /// The key of the open confirm's answer the pointer is on, as drawn
    /// ([`super::ChoiceSpan`]): its `y` or its `n`.
    pub confirm_choice: Option<crossterm::event::KeyCode>,
    /// The open prompt is a single-key confirm, waiting for its answer.
    pub confirm_waiting: bool,
    /// A `^a v` scrollback pager owns the pane's rect, hiding the live child
    /// behind it.
    pub has_scroll_pager: bool,
    /// The active tab's child has exited — there is nothing to forward to.
    pub pane_closed: bool,
    /// The pointer is over a row the renderer recorded as selectable chrome
    /// (`view.chrome_rows`, via `draw_chrome_line`).
    ///
    /// Region-independent on purpose, because chrome is drawn OVER the layout:
    /// the activity HUD paints on the list's rect, so `region_at` reports
    /// `Region::List` for it and a press there used to start a row selection in
    /// the list *underneath* the overlay. This is the same precedence problem
    /// `covering_pager` solves for pagers, and the same answer.
    pub over_chrome_row: bool,
    /// The pane's agent has a verified scroll keybinding
    /// ([`crate::agent::AgentProfile::wheel_scroll`]). Only consulted when the
    /// child does NOT want mouse — forwarding a real mouse report always wins.
    pub pane_scroll_keys: bool,
    /// The 0-based pane tab whose label the pointer is over, from
    /// [`super::tab_hit`]. `None` anywhere but the divider's tab bar — including
    /// the divider's cwd tail and the empty space past the last tab, which stay
    /// chrome-selectable.
    ///
    /// Resolved into the snapshot rather than inside [`route_mouse`] because the
    /// layout it needs is a `Vec` of spans, and the router is a `const fn` over
    /// a `Copy` snapshot.
    pub tab_under_pointer: Option<usize>,
    /// The prompt row has taken the divider's place
    /// ([`super::App::displaced_prompt_row`]): the row shows a prompt, a flash
    /// or an armed chord, and no tabs.
    pub prompt_on_divider: bool,
    /// The pointer is on the status bar's `⚠N` of unread stderr, as drawn.
    pub over_stderr_notice: bool,
    /// The chord for the active tab's held lines the pointer is on, as drawn
    /// ([`super::super::held_lines::HeldChordSpan`]).
    pub held_chord: Option<super::super::held_lines::HeldChord>,
    /// The pointer is on the background tasks' indicator, as drawn
    /// ([`super::TasksIndicator`]).
    pub over_tasks: bool,
    /// The pointer is on the preview of an unsent image, as drawn.
    pub over_paste_preview: bool,
    /// The status-bar segment the pointer is on, from the spans the renderer
    /// recorded with the bar ([`super::StatusRow`]): a project's label rather
    /// than the segment holding it. `None` off the bar.
    pub status_segment: Option<StatusSegment>,
    /// A chord is armed: the resolver takes the next key as its continuation,
    /// whether or not the which-key popup is drawn yet. An object's menu
    /// counts, though no chord opened it: a click beside it closes it too.
    pub chord_armed: bool,
    /// The open popup is an object's menu, which names one entry or tab: the
    /// wheel closes it rather than move the cursor off what it names.
    pub menu_open: bool,
    /// The file row a right-click is on, in a column listing a directory:
    /// [`super::App::list_row_at`], resolved only for a right-click.
    pub list_row: Option<(crate::app::state::Side, usize)>,
    /// The pointer is on the open which-key popup, as
    /// [`super::chord_hit::chord_hint_layout`] places it. Region-independent
    /// for the reason `covering_pager` is: the popup is drawn over the layout.
    pub over_chord_hint: bool,
    /// The popup's entry the pointer is on, from [`super::chord_hit::entry_at`]:
    /// `None` off the popup, on its blank cells, and on its border but for the
    /// part that says who claimed the entry.
    pub chord_row: Option<usize>,
}

impl MouseSnapshot {
    /// Whether an event over the pane may be handed to the child.
    ///
    /// Three conditions, each guarding a distinct way forwarding misbehaves:
    /// the child must have asked for mouse reporting (else the bytes land in its
    /// prompt as literal text — the #170 class), it must still be alive, and it
    /// must not be hidden behind a `^a v` scrollback pager, which owns the pane's
    /// rect and would otherwise have the wheel poke a child the user can't see.
    const fn can_forward_to_child(self) -> bool {
        self.pane_wants_mouse && !self.pane_closed && !self.has_scroll_pager
    }

    /// Whether spyc should do the selecting over the pane itself.
    ///
    /// Ordinary drags belong to a mouse-aware child. Ctrl+drag gives spyc the
    /// gesture explicitly, including surfaces where the child cannot select text.
    /// Both paths require a live, visible grid.
    const fn pane_is_selectable(self) -> bool {
        (self.force_pane_selection || !self.pane_wants_mouse)
            && !self.pane_closed
            && !self.has_scroll_pager
    }

    /// Whether a pending chord set now would ever be seen by the resolver.
    ///
    /// A leader chord is only safe to arm if the NEXT key reaches
    /// `Resolver::feed`. Two states break that, and in both the chord latches
    /// instead: a prompt (`handle_prompt_key` never feeds the resolver) and a
    /// focused **`Mount::Overlay`** pager, which `route_input` resolves to
    /// `PagerKey` for every key *including meta chords* — unlike `Mount::TopPane`,
    /// where meta deliberately escapes, so the leader works there.
    ///
    /// A latch is not merely cosmetic: the popup stays on screen, and the first
    /// key that eventually reaches the resolver is consumed as a continuation —
    /// in the leader menu `p` is a chdir and `P` overwrites PROJECT_HOME.
    const fn resolver_will_see_the_next_key(self) -> bool {
        !self.is_prompting && !matches!(self.pager_mount, Some(Mount::Overlay))
    }

    /// The object a right-click opens a menu for: a tab label, a pager, the
    /// background tasks' indicator, the pane divider or the split's, the agent
    /// strip, a status-bar segment, a file row, or the body of a live pane. A
    /// pager or chrome painted over the layout hides what is beneath it, and
    /// blank space is no object.
    const fn menu_at(self) -> Option<MenuAt> {
        // A tab label is drawn through the chrome funnel, so it is read first.
        if let Some(index) = self.tab_under_pointer {
            return Some(MenuAt::Tab(index));
        }
        if let Some(slot) = self.covering_pager {
            return Some(MenuAt::Pager(slot));
        }
        // The tasks' indicator is drawn on the divider or the status bar.
        if self.over_tasks {
            return Some(MenuAt::Tasks);
        }
        // So is the rest of the divider, unless the prompt row has taken it.
        if matches!(self.region, Some(Region::Divider)) && !self.prompt_on_divider {
            return Some(MenuAt::Divider);
        }
        // And the status bar.
        if let Some(segment) = self.status_segment
            && has_a_menu(segment)
        {
            return Some(MenuAt::Status(segment));
        }
        // And the agent strip.
        if matches!(self.region, Some(Region::AgentHud)) {
            return Some(MenuAt::AgentHud);
        }
        if self.over_chrome_row {
            return None;
        }
        if matches!(self.region, Some(Region::VDivider)) {
            return Some(MenuAt::VDivider);
        }
        if let Some((side, row)) = self.list_row {
            return Some(MenuAt::Row(side, row));
        }
        if matches!(self.region, Some(Region::Pane)) && !self.pane_closed && !self.has_scroll_pager
        {
            return Some(MenuAt::PaneBody);
        }
        None
    }
}

/// Whether a status-bar segment has a menu: the path, the column's state and
/// the chips' cells around their labels have none.
const fn has_a_menu(segment: StatusSegment) -> bool {
    !matches!(
        segment,
        StatusSegment::Projects
            | StatusSegment::Path
            | StatusSegment::PathUp(_)
            | StatusSegment::Suffix
    )
}

/// The key a click on open project `index`'s label stands for: `Space N`,
/// counted from 1.
pub const fn project_key(index: usize) -> ProjectAction {
    let n = if index < u8::MAX as usize {
        index as u8 + 1
    } else {
        u8::MAX
    };
    ProjectAction::ByIndex(n)
}

/// The key a click on a status-bar project stands for, and what it does, as
/// the click names them: `Space N` for a project's label, `Space j` for the
/// collapsed count. A project past the ninth has no key to name.
pub fn project_click_hint(action: ProjectAction) -> Option<(String, String)> {
    match action {
        ProjectAction::ByIndex(n @ 1..=9) => {
            Some((format!("Space {n}"), format!("go to project {n}")))
        }
        ProjectAction::List => Some(("Space j".to_string(), action.describe().to_string())),
        _ => None,
    }
}

/// What a left click on a status-bar `segment` does instead of selecting its
/// text: a project's label goes to that project and the collapsed count lists
/// them, as their keys do, the agent segment gives the pane the keyboard, and
/// a double-click on the session segment opens the `:` line to rename the session.
const fn status_click(segment: Option<StatusSegment>) -> Option<MouseSink> {
    match segment {
        Some(StatusSegment::ProjectLabel(index)) => Some(MouseSink::Project(project_key(index))),
        Some(StatusSegment::ProjectCount) => Some(MouseSink::Project(ProjectAction::List)),
        Some(StatusSegment::Agent) => Some(MouseSink::FocusPane),
        Some(StatusSegment::Session) => Some(MouseSink::NameSession),
        Some(StatusSegment::PathUp(levels)) => Some(MouseSink::ClimbTo(levels)),
        _ => None,
    }
}

/// What a click on something spyc tells the user of in its chrome does: a
/// chord for held lines, the tasks' indicator, the count of unread stderr or a
/// status-bar segment.
const fn notice_click(snap: MouseSnapshot) -> Option<MouseSink> {
    if let Some(chord) = snap.held_chord {
        return Some(MouseSink::HeldLines(chord));
    }
    if snap.over_tasks {
        return Some(MouseSink::TaskViewer);
    }
    if snap.over_stderr_notice {
        return Some(MouseSink::StderrLog);
    }
    status_click(snap.status_segment)
}

/// How long spyc waits, after sending an agent's `transcript_toggle_key`, before
/// it's willing to send it again — see [`ViewState::pane_view_sent`].
/// Comfortably longer than one local pty round trip, short enough to recover
/// quickly if the scrape genuinely never confirms.
pub const TOGGLE_SETTLE: std::time::Duration = std::time::Duration::from_millis(400);

/// A gap between wheel ticks longer than this ends the current scroll streak — a
/// paused-then-resumed scroll is a new gesture, not a continuation of the old
/// speed. Comfortably longer than the inter-tick gap during a continuous flick.
pub const STREAK_GAP: std::time::Duration = std::time::Duration::from_millis(500);

/// How long a same-direction streak must run before it escalates to a page-sized
/// step. Owner-specified ("say past 1 second").
pub const ESCALATE_AFTER: std::time::Duration = std::time::Duration::from_secs(1);

/// How many consecutive UP ticks (each within [`STREAK_GAP`] of the last) it takes
/// before a wheel gesture opens an agent's own scrollback view. Entering history is
/// a deliberate act, so it takes a deliberate gesture — one stray tick shouldn't
/// swap the pane out from under the user. Small enough that a real flick clears it
/// instantly; large enough that a jittery trackpad doesn't.
pub const OPEN_AFTER_UP_TICKS: u32 = 3;

/// Advance a wheel-scroll streak by one tick, and decide whether it has run long
/// enough to escalate. Pure (the `route.rs`/`focus.rs` template): takes `now` as a
/// parameter rather than reading the clock, so it's testable with synthetic
/// `Instant`s built via `checked_add`/`checked_sub` off a real `Instant::now()`
/// baseline (the same trick `codex_pin`'s tests use).
///
/// Restarts (rather than extending) the streak on a tab switch, a direction
/// change, or a gap longer than [`STREAK_GAP`] — each of those means "a new
/// gesture", not "the same one continuing", so none should inherit the old
/// streak's elapsed time or tick count.
pub fn scroll_streak_step(
    prev: Option<PaneScrollStreak>,
    tab_index: usize,
    dir: i8,
    now: std::time::Instant,
) -> (PaneScrollStreak, bool) {
    let restart = match prev {
        Some(s) => {
            s.tab_index != tab_index
                || s.dir != dir
                || now.duration_since(s.last_at).as_millis() > STREAK_GAP.as_millis()
        }
        None => true,
    };
    let (started_at, ticks) = if restart {
        (now, 1)
    } else {
        match prev {
            Some(s) => (s.started_at, s.ticks.saturating_add(1)),
            None => (now, 1), // unreachable: `prev.is_none()` implies `restart`
        }
    };
    let streak = PaneScrollStreak {
        tab_index,
        dir,
        started_at,
        last_at: now,
        ticks,
    };
    let escalate = now.duration_since(started_at).as_millis() >= ESCALATE_AFTER.as_millis();
    (streak, escalate)
}

/// What a wheel tick over an agent's own toggleable view should do — decided
/// PURELY from whether the view is open, the configured mode, and whether this
/// tick's streak has escalated. The impure half ([`App::send_agent_view_scroll_keys`])
/// is a thin wrapper: scrape for `is_open`, call this, translate the answer into
/// an effect + state mutation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentViewAction {
    /// Send the toggle key once, and start the settle guard.
    Toggle,
    /// Nothing this tick — `Off` mode while closed, or a toggle/close already
    /// sent and still settling.
    Nothing,
    /// Mount spyc's own `^a v` scrollback pager instead.
    UseSpycHistory,
    /// Send the agent's per-line scroll key, or its page key if `fast`.
    Scroll { fast: bool },
    /// Send the dedicated close key: already at the bottom, and still
    /// scrolling down has nowhere left to go — get out rather than no-op.
    Close,
}

/// Which way spyc last moved an agent's own scrollback view, and is waiting to
/// see land on screen. Held with the send instant in
/// [`crate::app::ViewState::pane_view_sent`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingViewIntent {
    /// [`AgentViewAction::Toggle`] — waiting for the marker to APPEAR.
    Open,
    /// [`AgentViewAction::Close`] — waiting for the marker to DISAPPEAR.
    Close,
}

/// Pure. Has the pending send landed, judged by what's on screen right now?
///
/// The confirmation is direction-specific, and that's the whole point: an `Open`
/// is confirmed by the marker appearing, a `Close` by it going away. Retiring the
/// guard on "marker present" regardless of intent looks equivalent and isn't —
/// after a close the marker is still there for a tick or two while the child
/// redraws, so the guard erased itself and every further wheel tick sent the close
/// key again. For codex that key is a bare `q`, so a single flick past the bottom
/// typed a run of `q`s into its composer.
pub const fn pending_view_confirmed(intent: PendingViewIntent, is_open: bool) -> bool {
    match intent {
        PendingViewIntent::Open => is_open,
        PendingViewIntent::Close => !is_open,
    }
}

/// Inputs to [`decide_agent_view_action`], bundled rather than four positional
/// `bool`s — each has a distinct meaning, and four bare bools at a call site is
/// exactly the shape that gets two of them silently transposed.
#[derive(Debug, Clone, Copy)]
pub struct AgentViewInputs {
    pub is_open: bool,
    /// `pane_view_sent`'s guard already resolved to a bool (elapsed vs.
    /// [`TOGGLE_SETTLE`]) — kept out of this function so it stays clock-free
    /// and trivially testable. Reused for BOTH directions of the open/close
    /// transition (see `send_agent_view_scroll_keys`'s doc): the same debounce
    /// that stops a fast-flick reopen also stops a re-close mid-settle.
    pub toggle_pending: bool,
    pub escalate: bool,
    pub at_bottom: bool,
    /// This tick's [`PaneScrollStreak::ticks`] — consecutive same-direction ticks,
    /// this one included. Only consulted while closed, as the "did the user mean
    /// it" half of the open gate.
    pub streak_ticks: u32,
}

/// Pure.
///
/// `dir`: -1 up, +1 down. Consulted twice: while CLOSED, only an up gesture may
/// open the view; while OPEN, it decides whether "at the bottom" should mean
/// "close" rather than "scroll" — scrolling UP at the bottom is just normal
/// scrolling.
pub const fn decide_agent_view_action(
    in_: AgentViewInputs,
    mode: crate::config::PaneScrollView,
    dir: i8,
) -> AgentViewAction {
    use crate::config::PaneScrollView as V;
    if !in_.is_open {
        // Only a sustained scroll UP opens history. Opening on a DOWN tick put
        // the pane in a flicker loop: the view opens at its bottom, so the next
        // down tick reads at-bottom and closes it, and the one after that
        // reopens — all while the user was only trying to scroll past the end of
        // the live buffer.
        if dir >= 0 || in_.streak_ticks < OPEN_AFTER_UP_TICKS {
            return AgentViewAction::Nothing;
        }
        return match mode {
            V::Off => AgentViewAction::Nothing,
            V::SpycHistory => AgentViewAction::UseSpycHistory,
            V::Native if in_.toggle_pending => AgentViewAction::Nothing,
            V::Native => AgentViewAction::Toggle,
        };
    }
    // Mode-independent: once open — however it got that way — "at the bottom,
    // still scrolling down" means the same thing regardless of how it opened.
    if dir > 0 && in_.at_bottom && !in_.toggle_pending {
        return AgentViewAction::Close;
    }
    AgentViewAction::Scroll { fast: in_.escalate }
}

/// Route one mouse event to a sink. Pure and total.
///
/// Order matters and mirrors `route_input`'s: a modal wins over everything, then
/// the region decides. A pager mounted as an overlay covers the list, so it takes
/// events aimed at the list region.
pub const fn route_mouse(snap: MouseSnapshot, gesture: Gesture) -> MouseSink {
    // A modal owns the whole screen; the pointer's region is irrelevant. A live
    // `!` capture is the one with a menu: its pager is the screen, and the
    // menu's own popup takes clicks over it, as `route_input` gives it keys.
    let capture = matches!(snap.modal, Some(Modal::Capture));
    if snap.modal.is_some() && !capture {
        return MouseSink::Swallow;
    }
    // The which-key popup is drawn over everything below it, so the pointer on
    // it reaches nothing beneath: no list row, no agent. A left click on one of
    // its rows fires that row, as the row's key would. A click anywhere else
    // while a chord is armed only disarms it, like every menu's outside click.
    // Acting as well would leave the chord armed for the next key, where the
    // leader's `p` changes directory and `x` closes the project. The wheel
    // beside a chord's popup scrolls as ever, and the chord waits; beside an
    // object's menu it closes the menu, which would otherwise go on naming an
    // entry the cursor had left.
    if snap.over_chord_hint {
        return match (gesture, snap.chord_row) {
            (Gesture::Left, Some(row)) => MouseSink::ChordRow(row),
            _ => MouseSink::Swallow,
        };
    }
    if snap.chord_armed && (snap.menu_open || !matches!(gesture, Gesture::Wheel)) {
        return MouseSink::DismissChord;
    }
    if snap.prompt_over_capture {
        return prompt_sink(gesture, snap);
    }
    if capture {
        return match gesture {
            Gesture::Right => MouseSink::ContextMenu(MenuAt::Pager(PagerSlot::Modal)),
            Gesture::Left | Gesture::Middle | Gesture::Wheel => MouseSink::Swallow,
        };
    }
    let Some(region) = snap.region else {
        return MouseSink::Swallow;
    };

    // A full-frame **modal pager** is the only interacting surface while it's open,
    // matching how `route_input` gives it every key including meta chords. Clicking
    // beside its box used to reach whatever the layout said was underneath —
    // selecting content in the pane "under" a pager the user is reading, which is
    // the POLA break reported against #228. Middle-click paste is kept (it targets
    // the pager's own search/jump prompt), and the wheel/left arms below still route
    // to it when the pointer is actually over its content. A left click beside its
    // box closes it, and reaches nothing else.
    if matches!(snap.pager_mount, Some(Mount::Overlay)) && !matches!(gesture, Gesture::Middle) {
        return modal_pager_sink(gesture, snap);
    }

    // A prompt owns the keyboard, so the only gesture that can mean anything is a
    // paste — which `handle_paste` already routes into the prompt buffer.
    //
    // Right-click especially must not act here. `enter_leader()` sets a pending
    // chord, but while prompting the next key goes to `handle_prompt_key`, which
    // never feeds the resolver and never calls `clear_chord_hint` — so `pending`
    // latches, the which-key popup sits on screen for the whole prompt, and the
    // first key after the prompt closes is eaten as a leader continuation. In that
    // menu `p` is a chdir and `P` overwrites PROJECT_HOME, so a stray right-click
    // could move the user's project root. The same latch is reachable with no
    // prompt at all, via a focused full-frame pager, which is why this is a
    // snapshot field rather than a check on `Mode` at one call site.
    if snap.is_prompting {
        return prompt_sink(gesture, snap);
    }

    // Middle and right are spyc's everywhere, never forwarded — otherwise the
    // gesture would be unavailable in exactly the region where the pane has
    // focus, which is where you'd reach for it. Documented alongside the
    // selection caveat, since `:mouse off` is the way to get the child's own
    // right-click menu back.
    match gesture {
        Gesture::Middle => return MouseSink::Paste,
        Gesture::Right => return right_click_sink(snap),
        Gesture::Left => {
            // An open pager owns the pointer wherever it is painted — checked
            // BEFORE the pane, which `region_at` would otherwise win for a pager
            // drawn over the pane's rect (forwarding the press into the agent and
            // making it start its own selection).
            if let Some(slot) = snap.covering_pager {
                return MouseSink::FocusAndSelect(slot);
            }
            if snap.over_paste_preview {
                return MouseSink::PastedImage;
            }
            // A tab label means "activate me", and it has to be tested BEFORE
            // recorded chrome: the divider is itself drawn through the chrome
            // funnel, so over a tab both flags are true and chrome-first would
            // silently turn every tab click back into a text selection.
            if let Some(index) = snap.tab_under_pointer {
                return MouseSink::PaneTab(index);
            }
            if let Some(sink) = notice_click(snap) {
                return sink;
            }
            // Recorded chrome outranks the layout beneath it, for the same
            // reason `covering_pager` does: it is painted on top. This is what
            // makes the activity HUD selectable instead of selecting list rows
            // through it, and it covers the prompt row when no prompt is open
            // (a flash, or an armed chord).
            if snap.over_chrome_row {
                return MouseSink::SelectChrome;
            }
            // Left is click-THROUGH: focus the region, and (for a mouse-aware
            // child) let the event reach it too. The pane is live and visible, so
            // swallowing the first click just to focus would read as broken.
            if matches!(region, Region::Pane)
                && snap.force_pane_selection
                && snap.pane_is_selectable()
            {
                return MouseSink::FocusAndSelectPane;
            }
            if matches!(region, Region::Pane) && snap.can_forward_to_child() {
                if snap.pane_selects_drags {
                    return MouseSink::FocusAndHoldPress;
                }
                return MouseSink::FocusAndForward;
            }
            // A live child that ignores mouse reports: nothing else can do the
            // selecting, so spyc does it over the visible grid. Gated on the child
            // being alive and not hidden behind a `^a v` pager, for the same reasons
            // forwarding is — selecting text off a dead or invisible grid is noise.
            if matches!(region, Region::Pane) && snap.pane_is_selectable() {
                return MouseSink::FocusAndSelectPane;
            }
            // A bare list (no pager over it): focus the column and start a row
            // selection, so drag-to-copy-filenames works where the names are.
            if matches!(region, Region::List) {
                return MouseSink::FocusAndSelectRows(crate::app::state::Side::Left);
            }
            if matches!(region, Region::RightColumn) {
                return MouseSink::FocusAndSelectRows(crate::app::state::Side::Right);
            }
            // The single-line chrome surfaces hold text and no keyboard focus, so a
            // press there can only mean "select this". The divider carries the tab
            // bar, where a custom session name is the thing worth copying.
            if matches!(region, Region::Status | Region::Divider | Region::AgentHud) {
                return MouseSink::SelectChrome;
            }
            return MouseSink::FocusRegion;
        }
        Gesture::Wheel => {
            // Same precedence, same reason: scroll the pager you are looking at,
            // not the agent behind it.
            if let Some(slot) = snap.covering_pager {
                return MouseSink::Pager(slot);
            }
        }
    }

    match region {
        // A pager over the list was already claimed by `covering_pager` above. What
        // reaches here is the list itself. The region names which column, so the
        // wheel scrolls the one under the pointer.
        Region::List => MouseSink::ListCursor(crate::app::state::Side::Left),
        Region::RightColumn => MouseSink::ListCursor(crate::app::state::Side::Right),
        Region::Pane => {
            if snap.can_forward_to_child() {
                MouseSink::PaneForward
            } else if snap.pane_closed || snap.has_scroll_pager {
                // The same two guards forwarding uses, hoisted so every arm below
                // inherits them: a dead child has nothing to scroll, and a `^a v`
                // pager owns the pane's rect (its own wheel handling is claimed
                // above by `covering_pager`), so anything here would move
                // something the user cannot see.
                MouseSink::Swallow
            } else if snap.pane_scroll_keys {
                // The child ignores mouse reports but scrolls on a keypress
                // (agy, codex).
                MouseSink::PaneScrollKeys
            } else {
                // Nothing to forward and no verified scroll key: claude in its
                // default inline TUI mode, or a plain shell. Forwarding is still
                // out — it types `\e[<64;20;5M` into a child that never asked
                // (the #170 class) — and so is synthesizing an Up that usually
                // recalls prompt history. What's left is spyc's OWN capture of
                // this pane, which is the history the wheel is reaching for.
                MouseSink::PaneHistory
            }
        }
        // Chrome. Nothing to scroll, and clicking it is a later addition (tab
        // bar hit-testing lives on the divider).
        Region::Divider | Region::Prompt | Region::Status | Region::VDivider | Region::AgentHud => {
            MouseSink::Swallow
        }
    }
}

/// A right-click, outside a modal and a prompt: the menu of the object under
/// it, else the leader's.
const fn right_click_sink(snap: MouseSnapshot) -> MouseSink {
    if !snap.resolver_will_see_the_next_key() {
        // Arming a chord nothing will consume latches it — see
        // `resolver_will_see_the_next_key`.
        MouseSink::Swallow
    } else if let Some(at) = snap.menu_at() {
        MouseSink::ContextMenu(at)
    } else {
        MouseSink::LeaderMenu
    }
}

/// A gesture while a full-frame modal pager is open: over its content when
/// `covering_pager` names the slot there, or beside its box. A question asked
/// over the pager keeps it: the click must not put away what it is about.
const fn modal_pager_sink(gesture: Gesture, snap: MouseSnapshot) -> MouseSink {
    if snap.beside_modal_pager && !snap.is_prompting && matches!(gesture, Gesture::Left) {
        return MouseSink::ClosePager;
    }
    match (gesture, snap.covering_pager) {
        (Gesture::Wheel, Some(slot)) => MouseSink::Pager(slot),
        (Gesture::Left, Some(slot)) => MouseSink::FocusAndSelect(slot),
        // Its menu, which arms no chord: an open menu hears the keys before the
        // pager does.
        (Gesture::Right, Some(PagerSlot::Modal)) => {
            MouseSink::ContextMenu(MenuAt::Pager(PagerSlot::Modal))
        }
        // Over the modal's frame but not its content: it still owns the event.
        _ => MouseSink::Swallow,
    }
}

/// A gesture while a prompt is open: a paste, the answer a confirm's drawn
/// `y` or `n` stands for (`confirm_choice`), or a selection of the prompt
/// row's own text (`over_chrome_row`). Any other click at a single-key
/// confirm (`confirm_waiting`) pulses the border, so the question is seen.
const fn prompt_sink(gesture: Gesture, snap: MouseSnapshot) -> MouseSink {
    let (over_chrome_row, confirm_waiting) = (snap.over_chrome_row, snap.confirm_waiting);
    match (gesture, snap.confirm_choice) {
        (Gesture::Middle, _) => MouseSink::Paste,
        // Nothing above the prompt took the event, so the key it stands for,
        // typed, reaches the prompt too.
        (Gesture::Left, Some(key)) => MouseSink::Answer(key),
        // Selecting the prompt row's own text is the exception, and safe:
        // the latch this arm guards against is a *chord* one — right-click
        // arms a pending sequence the prompt's key handler never consumes.
        // A left drag arms nothing and never reaches the resolver, so
        // copying the command you just typed costs the guard nothing.
        (Gesture::Left, None) if over_chrome_row => MouseSink::SelectChrome,
        (Gesture::Left | Gesture::Right, _) if confirm_waiting => MouseSink::NudgePrompt,
        (Gesture::Left | Gesture::Right | Gesture::Wheel, _) => MouseSink::Swallow,
    }
}

/// True when `(col, row)` is inside `rect`.
const fn hit(rect: Rect, col: u16, row: u16) -> bool {
    col >= rect.x && col < rect.x + rect.width && row >= rect.y && row < rect.y + rect.height
}

/// Resolve a pointer position to a [`Region`], or `None` when it lands on no
/// region spyc owns.
///
/// Checked most-specific first: the 1-column `vdivider` and the right column sit
/// *inside* what `compute_layout` calls `list`, so testing `list` first would
/// swallow both. `status` is checked before `prompt` for the same reason
/// `status_position = "bottom"` is the off-by-one trap `FrameLayout.top_unit`
/// documents — with the status row last, the two are adjacent.
pub const fn region_at(layout: &FrameLayout, col: u16, row: u16) -> Option<Region> {
    if let Some(pane) = layout.pane
        && hit(pane, col, row)
    {
        return Some(Region::Pane);
    }
    if let Some(strip) = layout.agent_hud
        && hit(strip, col, row)
    {
        return Some(Region::AgentHud);
    }
    if let Some(divider) = layout.divider
        && hit(divider, col, row)
    {
        return Some(Region::Divider);
    }
    if let Some(vdivider) = layout.vdivider
        && hit(vdivider, col, row)
    {
        return Some(Region::VDivider);
    }
    if let Some(right) = layout.right
        && hit(right, col, row)
    {
        return Some(Region::RightColumn);
    }
    if hit(layout.status, col, row) {
        return Some(Region::Status);
    }
    if hit(layout.prompt, col, row) {
        return Some(Region::Prompt);
    }
    if hit(layout.list, col, row) {
        return Some(Region::List);
    }
    None
}

// ── wiring: the impure half ───────────────────────────────────────────────

/// Clamp `(col, row)` into `view`'s last-rendered text, so a pointer beyond
/// any edge — including past the top/bottom, which the caller scrolls toward —
/// still names the nearest character instead of naming none. A pointer over
/// the time or line-number gutter clamps to the row's first text column, as
/// one left of the box does.
///
/// `None` only when the view has never rendered (`last_content_area` is
/// zero-sized) — there is no edge to clamp to.
pub fn clamp_to_area(view: &crate::ui::pager::PagerView, col: u16, row: u16) -> Option<(u16, u16)> {
    let area = view.last_content_area.get();
    if area.width == 0 || area.height == 0 {
        return None;
    }
    let right = area.x + area.width - 1;
    let gutter = u16::try_from(view.gutter_width()).unwrap_or(u16::MAX);
    let left = area.x.saturating_add(gutter).min(right);
    let col = col.clamp(left, right);
    let row = row.clamp(area.y, area.y + area.height - 1);
    Some((col, row))
}

#[cfg(test)]
mod tests {
    use super::{
        AgentViewAction, AgentViewInputs, Gesture, MouseSink, MouseSnapshot, OPEN_AFTER_UP_TICKS,
        PendingViewIntent, Region, decide_agent_view_action, pending_view_confirmed, region_at,
        route_mouse, scroll_streak_step,
    };
    use crate::app::App;
    use crate::app::pager_handler::PagerSlot;
    use crate::app::state::Side;
    use crate::config::StatusPosition;
    use crate::ui::pager::Mount;
    use ratatui::layout::Rect;
    /// Snapshot with nothing going on: no modal, no pager, child doesn't want
    /// mouse. Tests override the one field they're about.
    const fn snap(region: Option<Region>) -> MouseSnapshot {
        MouseSnapshot {
            modal: None,
            region,
            pager_mount: None,
            covering_pager: None,
            beside_modal_pager: false,
            pane_wants_mouse: false,
            force_pane_selection: false,
            pane_selects_drags: false,
            is_prompting: false,
            prompt_over_capture: false,
            confirm_choice: None,
            confirm_waiting: false,
            has_scroll_pager: false,
            pane_closed: false,
            pane_scroll_keys: false,
            tab_under_pointer: None,
            prompt_on_divider: false,
            over_chrome_row: false,
            over_stderr_notice: false,
            held_chord: None,
            over_tasks: false,
            over_paste_preview: false,
            status_segment: None,
            chord_armed: false,
            menu_open: false,
            list_row: None,
            over_chord_hint: false,
            chord_row: None,
        }
    }

    /// Only a left click on one of the popup's rows fires it; every other
    /// gesture on the popup, and a click on its border, does nothing.
    #[test]
    fn a_left_click_on_a_menu_row_fires_it_and_nothing_else_does() {
        let mut s = snap(Some(Region::Pane));
        s.pane_wants_mouse = true;
        s.chord_armed = true;
        s.over_chord_hint = true;
        s.chord_row = Some(2);
        assert_eq!(route_mouse(s, Gesture::Left), MouseSink::ChordRow(2));
        for gesture in [Gesture::Middle, Gesture::Right, Gesture::Wheel] {
            assert_eq!(route_mouse(s, gesture), MouseSink::Swallow, "{gesture:?}");
        }
        s.chord_row = None;
        assert_eq!(
            route_mouse(s, Gesture::Left),
            MouseSink::Swallow,
            "the border"
        );
    }

    /// The status bar is drawn through the chrome funnel too, so over the `⚠N`
    /// both flags are true; the notice must win or a click only selects it.
    #[test]
    fn the_stderr_notice_beats_chrome_selection_on_the_status_bar() {
        let mut s = snap(Some(Region::Status));
        s.over_chrome_row = true;
        s.over_stderr_notice = true;
        assert_eq!(route_mouse(s, Gesture::Left), MouseSink::StderrLog);
        assert_eq!(route_mouse(s, Gesture::Middle), MouseSink::Paste);
        assert_eq!(route_mouse(s, Gesture::Right), MouseSink::LeaderMenu);

        s.over_stderr_notice = false;
        assert_eq!(route_mouse(s, Gesture::Left), MouseSink::SelectChrome);
    }

    /// A modal or a prompt still owns the click, as it does over a tab label.
    #[test]
    fn a_modal_or_prompt_still_beats_the_stderr_notice() {
        use crate::app::modal::Modal;
        let mut s = snap(Some(Region::Status));
        s.over_stderr_notice = true;
        s.is_prompting = true;
        assert_eq!(route_mouse(s, Gesture::Left), MouseSink::Swallow);

        let mut s = snap(Some(Region::Status));
        s.over_stderr_notice = true;
        s.modal = Some(Modal::FindPicker);
        assert_eq!(route_mouse(s, Gesture::Left), MouseSink::Swallow);
    }

    /// The open which-key popup takes every gesture on it, whatever the layout
    /// says lies beneath — a forwardable pane included — and leaves the chord
    /// armed: a click on the menu is not a click beside it.
    #[test]
    fn the_open_chord_menu_owns_the_pointer_over_any_region() {
        for region in [
            Region::List,
            Region::RightColumn,
            Region::Pane,
            Region::Divider,
            Region::Status,
            Region::Prompt,
        ] {
            let mut s = snap(Some(region));
            s.pane_wants_mouse = true;
            s.chord_armed = true;
            s.over_chord_hint = true;
            for gesture in [
                Gesture::Left,
                Gesture::Middle,
                Gesture::Right,
                Gesture::Wheel,
            ] {
                assert_eq!(
                    route_mouse(s, gesture),
                    MouseSink::Swallow,
                    "{gesture:?} on the menu over {region:?}"
                );
            }
        }
    }

    /// Any click beside the popup while a chord is armed only disarms it; the
    /// wheel still scrolls what it is over. Unarmed, nothing changes.
    #[test]
    fn a_click_beside_an_armed_chord_only_disarms_it() {
        for region in [Region::List, Region::Pane, Region::Divider] {
            let mut s = snap(Some(region));
            s.pane_wants_mouse = true;
            s.chord_armed = true;
            for gesture in [Gesture::Left, Gesture::Middle, Gesture::Right] {
                assert_eq!(
                    route_mouse(s, gesture),
                    MouseSink::DismissChord,
                    "{gesture:?} beside the menu over {region:?}"
                );
            }
        }
        let mut armed = snap(Some(Region::List));
        armed.chord_armed = true;
        assert!(matches!(
            route_mouse(armed, Gesture::Wheel),
            MouseSink::ListCursor(_)
        ));
        assert_eq!(
            route_mouse(snap(Some(Region::List)), Gesture::Right),
            MouseSink::LeaderMenu,
            "an unarmed right-click still opens the leader"
        );
    }

    /// The interaction the two features create: the divider is itself a recorded
    /// chrome row, so over a tab label BOTH flags are true in production. The tab
    /// must win, or #279's whole point is undone by chrome selection.
    #[test]
    fn a_tab_label_beats_chrome_selection_on_the_same_row() {
        let mut s = snap(Some(Region::Divider));
        s.tab_under_pointer = Some(1);
        s.over_chrome_row = true; // the divider is drawn through the chrome funnel
        assert_eq!(route_mouse(s, Gesture::Left), MouseSink::PaneTab(1));

        // Off the labels, the same row still selects — the cwd tail stays copyable.
        s.tab_under_pointer = None;
        assert_eq!(route_mouse(s, Gesture::Left), MouseSink::SelectChrome);
    }

    /// Left-clicking a tab label activates that tab instead of selecting text.
    #[test]
    fn a_left_press_on_a_tab_label_switches_to_it() {
        let mut s = snap(Some(Region::Divider));
        s.tab_under_pointer = Some(2);
        assert_eq!(route_mouse(s, Gesture::Left), MouseSink::PaneTab(2));
    }

    /// The rest of the divider stays selectable — the live cwd printed in its
    /// tail is the thing worth copying from that row.
    #[test]
    fn the_dividers_non_tab_columns_still_select() {
        let s = snap(Some(Region::Divider));
        assert_eq!(s.tab_under_pointer, None);
        assert_eq!(route_mouse(s, Gesture::Left), MouseSink::SelectChrome);
    }

    /// Middle stays paste everywhere — a tab label is not an exception to
    /// that, and making it one would remove the only way to reach it over the
    /// divider. A right-click on a tab label opens that tab's menu
    /// (`menu_tests.rs`).
    #[test]
    fn middle_click_over_a_tab_still_pastes() {
        let mut s = snap(Some(Region::Divider));
        s.tab_under_pointer = Some(0);
        assert_eq!(route_mouse(s, Gesture::Middle), MouseSink::Paste);
    }

    /// A modal or an open prompt still wins: tab activation must not become a
    /// hole in the guards that keep a click from reaching past an overlay or
    /// latching a chord while prompting.
    #[test]
    fn a_modal_or_prompt_still_beats_tab_activation() {
        use crate::app::modal::Modal;
        let mut s = snap(Some(Region::Divider));
        s.tab_under_pointer = Some(1);
        s.is_prompting = true;
        assert_eq!(route_mouse(s, Gesture::Left), MouseSink::Swallow);

        let mut s = snap(Some(Region::Divider));
        s.tab_under_pointer = Some(1);
        s.modal = Some(Modal::FindPicker);
        assert_eq!(route_mouse(s, Gesture::Left), MouseSink::Swallow);
    }

    /// The `:` line is selectable WHILE prompting — the whole point, since the
    /// command you want to copy only exists while the prompt is open.
    #[test]
    fn the_prompt_row_selects_while_prompting() {
        let mut s = snap(Some(Region::Prompt));
        s.is_prompting = true;
        s.over_chrome_row = true;
        assert_eq!(route_mouse(s, Gesture::Left), MouseSink::SelectChrome);
    }

    /// …but only ON the prompt row. Elsewhere the prompt still swallows, so a
    /// stray click can't act while the keyboard belongs to the prompt.
    #[test]
    fn prompting_still_swallows_a_press_off_the_chrome_row() {
        let mut s = snap(Some(Region::List));
        s.is_prompting = true;
        assert_eq!(route_mouse(s, Gesture::Left), MouseSink::Swallow);
    }

    /// The chord latch this guard exists for is right-click's, and it must
    /// survive: arming a leader chord the prompt never consumes leaves the
    /// which-key popup up and eats the next key, where `Space P` overwrites
    /// PROJECT_HOME.
    #[test]
    fn a_right_click_on_the_prompt_row_still_arms_nothing() {
        let mut s = snap(Some(Region::Prompt));
        s.is_prompting = true;
        s.over_chrome_row = true;
        assert_eq!(route_mouse(s, Gesture::Right), MouseSink::Swallow);
        assert_eq!(route_mouse(s, Gesture::Middle), MouseSink::Paste);
    }

    /// The activity HUD paints over the list, so a press on it must select the
    /// HUD — not start a row selection in the list underneath.
    #[test]
    fn chrome_over_the_list_selects_the_chrome_not_the_rows() {
        let mut s = snap(Some(Region::List));
        assert_eq!(
            route_mouse(s, Gesture::Left),
            MouseSink::FocusAndSelectRows(Side::Left),
            "without the overlay, the list still selects rows"
        );
        s.over_chrome_row = true;
        assert_eq!(route_mouse(s, Gesture::Left), MouseSink::SelectChrome);
    }

    /// A pager still outranks recorded chrome: it is drawn over everything and
    /// owns the pointer, which is the precedence #228 established.
    #[test]
    fn a_covering_pager_still_beats_recorded_chrome() {
        let mut s = snap(Some(Region::List));
        s.over_chrome_row = true;
        s.covering_pager = Some(PagerSlot::Top);
        assert_eq!(
            route_mouse(s, Gesture::Left),
            MouseSink::FocusAndSelect(PagerSlot::Top)
        );
    }

    #[test]
    fn every_modal_swallows_the_event() {
        use crate::app::modal::Modal;
        // Whatever the pointer is over, a modal owns the screen. Listed
        // explicitly rather than looped so a new `Modal` variant is a visible
        // decision here, not a silent default.
        for modal in [
            Modal::FindPicker,
            Modal::Capture,
            Modal::OverlayDismiss,
            Modal::QuickSelect,
            Modal::Harpoon,
        ] {
            for region in [Region::List, Region::Pane, Region::RightColumn] {
                let s = MouseSnapshot {
                    modal: Some(modal),
                    ..snap(Some(region))
                };
                assert_eq!(
                    route_mouse(s, Gesture::Wheel),
                    MouseSink::Swallow,
                    "{modal:?} over {region:?} must swallow"
                );
            }
        }
    }

    #[test]
    fn pointer_over_the_pane_routes_to_the_pane_even_when_the_list_has_the_keyboard() {
        // The ergonomics win, and the reason routing hit-tests the pointer: the
        // snapshot carries no focus field at all, so there is nothing here that
        // *could* make keyboard focus override the pointer.
        let s = MouseSnapshot {
            pane_wants_mouse: true,
            ..snap(Some(Region::Pane))
        };
        assert_eq!(route_mouse(s, Gesture::Wheel), MouseSink::PaneForward);
    }

    /// A child that never enabled mouse mode is never forwarded to — that's the
    /// #170 class, `\e[<64;20;5M` typed into its prompt. With no verified scroll
    /// key either (inline claude, a plain shell) the wheel scrolls the history
    /// **spyc** captured for the pane; silence was the old answer, and it read as
    /// "scrolling doesn't work".
    #[test]
    fn pane_child_without_mouse_mode_gets_spycs_history_never_a_forward() {
        let s = snap(Some(Region::Pane));
        assert!(!s.pane_wants_mouse && !s.pane_scroll_keys);
        assert_eq!(route_mouse(s, Gesture::Wheel), MouseSink::PaneHistory);
    }

    /// An agent that ignores mouse reports but scrolls on a keypress (agy) gets
    /// its keys instead of silence — the regression `[mouse] capture` introduced
    /// by turning DEC 1007's wheel-to-arrows translation off.
    #[test]
    fn non_mouse_child_with_a_verified_scroll_key_gets_keys() {
        let s = MouseSnapshot {
            pane_scroll_keys: true,
            ..snap(Some(Region::Pane))
        };
        assert_eq!(route_mouse(s, Gesture::Wheel), MouseSink::PaneScrollKeys);
    }

    /// Forwarding a real mouse report always beats synthesizing keys: a child that
    /// speaks mouse gets exact coordinates, which keys cannot express.
    #[test]
    fn forwarding_wins_over_scroll_keys_when_the_child_speaks_mouse() {
        let s = MouseSnapshot {
            pane_wants_mouse: true,
            pane_scroll_keys: true,
            ..snap(Some(Region::Pane))
        };
        assert_eq!(route_mouse(s, Gesture::Wheel), MouseSink::PaneForward);
    }

    /// Same two guards forwarding uses. A dead child has nothing to scroll, and a
    /// `^a v` pager owns the pane's rect — scrolling the child behind it would move
    /// something the user cannot see. Covers both non-forward arms: with a verified
    /// scroll key and without one (where the wheel would otherwise reach for
    /// spyc's own capture), since both would act on a pane that isn't there.
    #[test]
    fn wheel_over_the_pane_is_suppressed_for_a_dead_or_covered_child() {
        for keys in [true, false] {
            for (closed, covered) in [(true, false), (false, true)] {
                let s = MouseSnapshot {
                    pane_scroll_keys: keys,
                    pane_closed: closed,
                    has_scroll_pager: covered,
                    ..snap(Some(Region::Pane))
                };
                assert_eq!(
                    route_mouse(s, Gesture::Wheel),
                    MouseSink::Swallow,
                    "scroll_keys={keys} closed={closed} covered={covered}"
                );
            }
        }
    }

    /// A left press on a covered pager anchors a text selection in THAT pager's
    /// slot — whichever region the layout says is underneath.
    #[test]
    fn left_press_on_a_pager_starts_a_selection() {
        for (slot, region) in [
            (PagerSlot::Top, Region::List),
            (PagerSlot::Right, Region::RightColumn),
            (PagerSlot::Scrollback, Region::Pane),
        ] {
            let s = MouseSnapshot {
                covering_pager: Some(slot),
                ..snap(Some(region))
            };
            assert_eq!(
                route_mouse(s, Gesture::Left),
                MouseSink::FocusAndSelect(slot),
                "{slot:?} under a pointer over {region:?}"
            );
        }
    }

    /// With no pager over it, a left press on the list focuses the column AND
    /// anchors a row selection — that's how drag-to-copy-filenames starts. The
    /// side comes from the region, so `b` never selects in `a`.
    #[test]
    fn left_press_on_the_bare_list_selects_rows_in_that_column() {
        assert_eq!(
            route_mouse(snap(Some(Region::List)), Gesture::Left),
            MouseSink::FocusAndSelectRows(Side::Left)
        );
        assert_eq!(
            route_mouse(snap(Some(Region::RightColumn)), Gesture::Left),
            MouseSink::FocusAndSelectRows(Side::Right)
        );
    }

    /// Selection must not steal the click-through contract: a press over a
    /// mouse-aware child still focuses AND forwards, even with a pager mounted up
    /// top (the `D` + pane coexistence case).
    #[test]
    fn left_press_on_a_mouse_aware_pane_still_forwards_with_a_pager_mounted() {
        let s = MouseSnapshot {
            pane_wants_mouse: true,
            pager_mount: Some(Mount::TopPane),
            ..snap(Some(Region::Pane))
        };
        assert_eq!(route_mouse(s, Gesture::Left), MouseSink::FocusAndForward);
    }

    /// A prompt still wins over starting a selection — the arm that keeps a
    /// right-click from latching a chord also covers left.
    /// At a single-key confirm, a left or right click that answers nothing
    /// pulses the border; a click on its `y` still answers, the wheel stays
    /// inert and the middle button still pastes. A typed prompt only swallows.
    #[test]
    fn a_click_that_answers_nothing_at_a_confirm_pulses_the_border() {
        let confirm = MouseSnapshot {
            is_prompting: true,
            confirm_waiting: true,
            ..snap(Some(Region::List))
        };
        assert_eq!(route_mouse(confirm, Gesture::Left), MouseSink::NudgePrompt);
        assert_eq!(route_mouse(confirm, Gesture::Right), MouseSink::NudgePrompt);
        assert_eq!(route_mouse(confirm, Gesture::Wheel), MouseSink::Swallow);
        assert_eq!(route_mouse(confirm, Gesture::Middle), MouseSink::Paste);
        let on_yes = MouseSnapshot {
            confirm_choice: Some(crossterm::event::KeyCode::Char('y')),
            ..confirm
        };
        assert_eq!(
            route_mouse(on_yes, Gesture::Left),
            MouseSink::Answer(crossterm::event::KeyCode::Char('y'))
        );
        let typed = MouseSnapshot {
            confirm_waiting: false,
            ..confirm
        };
        assert_eq!(route_mouse(typed, Gesture::Left), MouseSink::Swallow);
    }

    #[test]
    fn a_prompt_suppresses_selection() {
        let s = MouseSnapshot {
            is_prompting: true,
            pager_mount: Some(Mount::Overlay),
            ..snap(Some(Region::List))
        };
        assert_eq!(route_mouse(s, Gesture::Left), MouseSink::Swallow);
    }

    #[test]
    fn list_routes_to_the_cursor_or_to_a_pager_covering_it() {
        // The side comes from the REGION, so the wheel scrolls the column under the
        // pointer rather than the focused one.
        assert_eq!(
            route_mouse(snap(Some(Region::List)), Gesture::Wheel),
            MouseSink::ListCursor(Side::Left)
        );
        assert_eq!(
            route_mouse(snap(Some(Region::RightColumn)), Gesture::Wheel),
            MouseSink::ListCursor(Side::Right)
        );
        // A pager COVERING the pointer takes those events.
        for slot in [PagerSlot::Modal, PagerSlot::Top] {
            let s = MouseSnapshot {
                covering_pager: Some(slot),
                ..snap(Some(Region::List))
            };
            assert_eq!(route_mouse(s, Gesture::Wheel), MouseSink::Pager(slot));
        }
    }

    #[test]
    fn chrome_and_off_frame_swallow() {
        for region in [
            Region::Divider,
            Region::Prompt,
            Region::Status,
            Region::VDivider,
        ] {
            assert_eq!(
                route_mouse(snap(Some(region)), Gesture::Wheel),
                MouseSink::Swallow,
                "{region:?}"
            );
        }
        assert_eq!(route_mouse(snap(None), Gesture::Wheel), MouseSink::Swallow);
    }

    /// Hit-testing against the real `compute_layout`, for both status positions.
    /// `status_position = "bottom"` is the case `FrameLayout.top_unit`'s doc
    /// calls out as the off-by-one trap, so it's not optional coverage.
    #[test]
    fn hit_test_resolves_each_region_for_both_status_positions() {
        let area = Rect::new(0, 0, 80, 24);
        for pos in [StatusPosition::Top, StatusPosition::Bottom] {
            let layout = App::compute_layout(area, true, 40, pos);

            let pane = layout.pane.expect("pane_open = true");
            assert_eq!(
                region_at(&layout, pane.x, pane.y),
                Some(Region::Pane),
                "{pos:?}: pane origin"
            );
            let divider = layout.divider.expect("pane_open = true");
            assert_eq!(
                region_at(&layout, divider.x, divider.y),
                Some(Region::Divider),
                "{pos:?}: divider"
            );
            assert_eq!(
                region_at(&layout, layout.status.x, layout.status.y),
                Some(Region::Status),
                "{pos:?}: status row — the position that moves"
            );
            assert_eq!(
                region_at(&layout, layout.prompt.x, layout.prompt.y),
                Some(Region::Prompt),
                "{pos:?}: prompt"
            );
            assert_eq!(
                region_at(&layout, layout.list.x, layout.list.y),
                Some(Region::List),
                "{pos:?}: list origin"
            );
        }
    }

    #[test]
    fn hit_test_with_no_pane_has_no_pane_or_divider_region() {
        let layout = App::compute_layout(Rect::new(0, 0, 80, 24), false, 40, StatusPosition::Top);
        assert!(layout.pane.is_none() && layout.divider.is_none());
        // Every row of a pane-less frame resolves to something other than Pane.
        for row in 0..24 {
            assert_ne!(region_at(&layout, 0, row), Some(Region::Pane), "row {row}");
        }
    }

    /// Middle and right are spyc's from EVERY region, including over a
    /// mouse-aware child. Forwarding them would make the gesture unavailable in
    /// exactly the region where the pane holds focus — which is where a user
    /// would reach for it. Which menu a right-click opens is `menu_tests.rs`'s.
    #[test]
    fn middle_and_right_are_never_forwarded_even_to_a_mouse_aware_child() {
        for region in [Region::List, Region::Pane, Region::RightColumn] {
            let s = MouseSnapshot {
                pane_wants_mouse: true,
                ..snap(Some(region))
            };
            assert_eq!(
                route_mouse(s, Gesture::Middle),
                MouseSink::Paste,
                "{region:?}: middle-click pastes"
            );
            let right = route_mouse(s, Gesture::Right);
            assert!(
                !matches!(
                    right,
                    MouseSink::PaneForward | MouseSink::FocusAndForward | MouseSink::Swallow
                ),
                "{region:?}: right-click opens a menu, never reaching the child: {right:?}"
            );
        }
    }

    /// Left is click-through: over a mouse-aware child it focuses the pane **and**
    /// the event reaches the child; everywhere else it just moves the keyboard.
    ///
    /// The sink carries both halves for a reason. The previous `PaneForward` did
    /// only the forwarding, so the keyboard stayed in the file list after clicking
    /// into the agent — and this test still passed, because a sink's name says
    /// nothing about what the handler does with it.
    #[test]
    fn left_click_focuses_but_forwards_into_a_mouse_aware_pane() {
        let aware = MouseSnapshot {
            pane_wants_mouse: true,
            ..snap(Some(Region::Pane))
        };
        assert_eq!(
            route_mouse(aware, Gesture::Left),
            MouseSink::FocusAndForward,
            "must do both, not just forward"
        );

        // A child that never asked for mouse is never FORWARDED to — the #170 gate
        // applies to buttons exactly as it does to the wheel. It now gets a
        // spyc-side selection instead of a bare focus; see
        // `a_non_mouse_pane_selects_instead_of_merely_focusing`.
        let unaware = snap(Some(Region::Pane));
        assert_eq!(
            route_mouse(unaware, Gesture::Left),
            MouseSink::FocusAndSelectPane
        );

        // A list press focuses AND starts a row selection; see
        // `left_press_on_the_bare_list_selects_rows_in_that_column`.
        for (region, side) in [
            (Region::List, Side::Left),
            (Region::RightColumn, Side::Right),
        ] {
            assert_eq!(
                route_mouse(snap(Some(region)), Gesture::Left),
                MouseSink::FocusAndSelectRows(side),
                "{region:?}"
            );
        }
    }

    /// **A right-click during a prompt must not latch a leader chord.**
    ///
    /// No prompt is a `Modal` — they are all `Mode::Prompting` — so without
    /// `is_prompting` on the snapshot this fell through to `LeaderMenu`.
    /// `enter_leader()` sets a pending chord, but while prompting the next key
    /// goes to `handle_prompt_key`, which never feeds the resolver and never
    /// calls `clear_chord_hint`. So `pending` latched: the which-key popup sat on
    /// screen for the whole prompt, and the first key after it closed was eaten as
    /// a leader continuation — where `p` is a chdir and `P` overwrites
    /// PROJECT_HOME. A stray right-click could move the user's project root.
    #[test]
    fn a_prompt_swallows_every_gesture_except_paste() {
        for region in [Region::List, Region::Pane, Region::RightColumn] {
            let prompting = MouseSnapshot {
                is_prompting: true,
                // Even over a mouse-aware child, and even with a pager mounted.
                pane_wants_mouse: true,
                ..snap(Some(region))
            };
            for gesture in [Gesture::Right, Gesture::Left, Gesture::Wheel] {
                assert_eq!(
                    route_mouse(prompting, gesture),
                    MouseSink::Swallow,
                    "{gesture:?} over {region:?} must not act while a prompt is open"
                );
            }
            // Paste is the one gesture that means something mid-prompt:
            // `handle_paste` routes it into the prompt buffer, newlines stripped.
            assert_eq!(
                route_mouse(prompting, Gesture::Middle),
                MouseSink::Paste,
                "{region:?}: middle-click still pastes into the prompt"
            );
        }
    }

    /// The leader latch is reachable with **no prompt at all**: a focused
    /// `Mount::Overlay` pager (`:grep` results, `?` help, a git view, `:graveyard`)
    /// resolves every key to `PagerKey` — meta chords included — so a chord armed
    /// by a right-click sits pending until the pager closes, then eats the next key.
    ///
    /// `Mount::TopPane` is deliberately NOT gated: `route_input` lets meta escape
    /// to the resolver there, so the leader menu works as intended.
    #[test]
    fn right_click_over_a_modal_pager_does_not_arm_a_chord_nothing_will_consume() {
        let overlay = MouseSnapshot {
            pager_mount: Some(Mount::Overlay),
            ..snap(Some(Region::List))
        };
        assert_eq!(
            route_mouse(overlay, Gesture::Right),
            MouseSink::Swallow,
            "an Overlay pager swallows every key, so the chord would latch"
        );

        let top = MouseSnapshot {
            pager_mount: Some(Mount::TopPane),
            ..snap(Some(Region::List))
        };
        assert_eq!(
            route_mouse(top, Gesture::Right),
            MouseSink::LeaderMenu,
            "meta escapes a TopPane pager, so the leader is safe to arm"
        );

        // With no pager and no prompt it arms normally.
        assert_eq!(
            route_mouse(snap(Some(Region::List)), Gesture::Right),
            MouseSink::LeaderMenu
        );
    }

    /// A `^a v` scrollback owns the pane's rect, so the live child is hidden
    /// behind it — forwarding there sends input to something the user cannot see.
    #[test]
    fn an_open_scrollback_stops_forwarding_to_the_hidden_child() {
        let s = MouseSnapshot {
            pane_wants_mouse: true,
            has_scroll_pager: true,
            ..snap(Some(Region::Pane))
        };
        assert_eq!(route_mouse(s, Gesture::Wheel), MouseSink::Swallow);
        // Left-click still moves focus — it just doesn't reach the child.
        assert_eq!(route_mouse(s, Gesture::Left), MouseSink::FocusRegion);
    }

    /// An exited child has nothing to receive the event. `pane_wants_mouse` may
    /// still read true if the engine retains the mode after the child dies, so the
    /// closed check has to be its own condition rather than relying on that.
    #[test]
    fn a_closed_pane_is_never_forwarded_to() {
        let s = MouseSnapshot {
            pane_wants_mouse: true,
            pane_closed: true,
            ..snap(Some(Region::Pane))
        };
        assert_eq!(route_mouse(s, Gesture::Wheel), MouseSink::Swallow);
        assert_eq!(route_mouse(s, Gesture::Left), MouseSink::FocusRegion);
    }

    /// A modal still wins over every button, not just the wheel.
    #[test]
    fn a_modal_swallows_buttons_too() {
        use crate::app::modal::Modal;
        let s = MouseSnapshot {
            modal: Some(Modal::FindPicker),
            pane_wants_mouse: true,
            ..snap(Some(Region::Pane))
        };
        for gesture in [
            Gesture::Left,
            Gesture::Middle,
            Gesture::Right,
            Gesture::Wheel,
        ] {
            assert_eq!(
                route_mouse(s, gesture),
                MouseSink::Swallow,
                "{gesture:?} must not bypass a modal"
            );
        }
    }

    /// Clicking chrome or off-frame moves nothing — but middle/right still act,
    /// since they aren't about the region.
    ///
    /// `Status` and `Divider` are excluded: they hold text and no keyboard focus, so
    /// a press there starts a selection — see
    /// `chrome_lines_start_a_selection_rather_than_taking_focus`.
    #[test]
    fn chrome_focuses_nothing_but_still_pastes_and_opens_the_menu() {
        // Only the prompt row is left: `Status` and `Divider` now start selections.
        let prompt = snap(Some(Region::Prompt));
        assert_eq!(
            route_mouse(prompt, Gesture::Left),
            MouseSink::FocusRegion,
            "routed, then `focus_region` no-ops on chrome"
        );
        assert_eq!(route_mouse(prompt, Gesture::Middle), MouseSink::Paste);
        assert_eq!(route_mouse(prompt, Gesture::Right), MouseSink::LeaderMenu);
    }

    /// Coordinate translation, for both `status_position` values — the trap
    /// `FrameLayout.top_unit`'s doc calls out, since the pane's row origin moves
    /// with the status row. Frame row `R` inside a pane starting at row `Y` must
    /// reach the child as pane row `R - Y`; skipping this makes clicks land
    /// `pane.y` rows off, which reads as the child's bug rather than ours.
    ///
    /// Run over an offset frame origin as well as `0,0`. `compute_layout` gives
    /// the pane `x == area.x`, which is 0 for every layout production reaches
    /// today — so the column assertion below held equally whether `mouse_report`
    /// subtracted the origin or ignored it, and dropping the subtraction was a
    /// green change. The row half has had its `pane.y > 0` premise since it was
    /// written; this is the same premise on the other axis.
    #[test]
    fn mouse_report_translates_into_the_panes_coordinate_space() {
        use crossterm::event::{KeyModifiers, MouseEvent, MouseEventKind};

        for (pos, origin_x) in [
            (StatusPosition::Top, 0u16),
            (StatusPosition::Top, 7),
            (StatusPosition::Bottom, 0),
            (StatusPosition::Bottom, 7),
        ] {
            let layout = App::compute_layout(Rect::new(origin_x, 0, 80, 24), true, 40, pos);
            let pane = layout.pane.expect("pane_open = true");
            assert!(
                pane.y > 0,
                "{pos:?}: pane must be offset for this to prove anything"
            );
            assert_eq!(
                pane.x, origin_x,
                "{pos:?}: the frame origin must reach the pane, or the column \
                 assertions below prove nothing"
            );

            // Two rows into the pane, five columns in.
            let ev = MouseEvent {
                kind: MouseEventKind::ScrollUp,
                column: pane.x + 5,
                row: pane.y + 2,
                modifiers: KeyModifiers::NONE,
            };
            let report = crate::app::mouse::forward::mouse_report(ev, &layout)
                .expect("wheel is forwardable");
            assert_eq!(report.row, 2, "{pos:?}: row must be pane-relative");
            assert_eq!(report.col, 5, "{pos:?}: col must be pane-relative");
            assert_eq!(report.button, 64, "wheel up");
            assert!(!report.release, "a wheel tick has no release half");

            // The pane's own origin is the child's 0,0.
            let at_origin = MouseEvent {
                kind: MouseEventKind::ScrollDown,
                column: pane.x,
                row: pane.y,
                modifiers: KeyModifiers::NONE,
            };
            let report = crate::app::mouse::forward::mouse_report(at_origin, &layout)
                .expect("wheel is forwardable");
            assert_eq!((report.col, report.row), (0, 0), "{pos:?}: pane origin");
            assert_eq!(report.button, 65, "wheel down");
        }
    }

    /// **Every gesture must encode as its own xterm button.**
    ///
    /// The bug this pins: the encoder used to be wheel-shaped —
    /// `wheel_report(ev, up, ..)` with `button: if up { 64 } else { 65 }` — so when
    /// buttons started routing through it they arrived with `up = false` and every
    /// click went out as **wheel-down**. Claude's decoder reads 65 as a wheel tick
    /// and its button decoder rejects anything with bit 64 set, so a left-click
    /// scrolled the agent and never clicked. The old test only ever passed
    /// `ScrollUp`/`ScrollDown`, so it sailed through.
    #[test]
    fn every_button_encodes_as_itself_not_as_a_wheel_tick() {
        use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

        let layout = App::compute_layout(Rect::new(0, 0, 80, 24), true, 40, StatusPosition::Top);
        let pane = layout.pane.expect("pane_open = true");
        let at = |kind| MouseEvent {
            kind,
            column: pane.x + 3,
            row: pane.y + 1,
            modifiers: KeyModifiers::NONE,
        };

        // xterm: 0/1/2 = left/middle/right; 64/65 = wheel up/down. A drag is the
        // held button with the motion flag — `encode_mouse` turns that into bit 32.
        for (kind, button, release, motion) in [
            (MouseEventKind::Down(MouseButton::Left), 0, false, false),
            (MouseEventKind::Down(MouseButton::Middle), 1, false, false),
            (MouseEventKind::Down(MouseButton::Right), 2, false, false),
            (MouseEventKind::Up(MouseButton::Left), 0, true, false),
            (MouseEventKind::Up(MouseButton::Middle), 1, true, false),
            (MouseEventKind::Up(MouseButton::Right), 2, true, false),
            (MouseEventKind::Drag(MouseButton::Left), 0, false, true),
            (MouseEventKind::Drag(MouseButton::Middle), 1, false, true),
            (MouseEventKind::Drag(MouseButton::Right), 2, false, true),
            (MouseEventKind::ScrollUp, 64, false, false),
            (MouseEventKind::ScrollDown, 65, false, false),
        ] {
            let r =
                crate::app::mouse::forward::mouse_report(at(kind), &layout).expect("forwardable");
            assert_eq!(r.button, button, "{kind:?} must encode button {button}");
            assert_eq!(r.release, release, "{kind:?} release flag");
            assert_eq!(r.motion, motion, "{kind:?} motion flag");
            // The wheel bit must not leak onto a real button, and vice versa.
            assert_eq!(
                r.button & 64 != 0,
                matches!(kind, MouseEventKind::ScrollUp | MouseEventKind::ScrollDown),
                "{kind:?}: bit 64 marks a wheel tick and nothing else"
            );
        }

        // Buttonless motion and horizontal wheel are not forwarded at all.
        // `Moved` in particular: spyc asks for 1002, which reports motion only
        // while a button is held, so a `Moved` is motion nobody requested.
        for kind in [
            MouseEventKind::Moved,
            MouseEventKind::ScrollLeft,
            MouseEventKind::ScrollRight,
        ] {
            assert!(
                crate::app::mouse::forward::mouse_report(at(kind), &layout).is_none(),
                "{kind:?} must not be forwarded"
            );
        }
    }

    #[test]
    fn hit_test_returns_none_outside_the_frame() {
        let layout = App::compute_layout(Rect::new(0, 0, 80, 24), true, 40, StatusPosition::Top);
        assert_eq!(region_at(&layout, 200, 5), None, "past the right edge");
        assert_eq!(region_at(&layout, 5, 200), None, "past the bottom");
    }
    // ── an open pager outranks the region painted beneath it ──────────────

    /// **The bug this pins.** An `Overlay` pager renders into `frame.area()` and a
    /// `^a v` scrollback renders into the pane's rect, but `region_at` tests
    /// `layout.pane` FIRST — so the pointer over either resolved to `Region::Pane`.
    /// The wheel then scrolled the agent *behind* a full-screen pager, and a left
    /// click was forwarded into it, which is what made claude start its own
    /// selection underneath the pager the user was reading.
    #[test]
    fn a_pager_covering_the_pane_outranks_the_pane() {
        for slot in [PagerSlot::Modal, PagerSlot::Scrollback] {
            let s = MouseSnapshot {
                covering_pager: Some(slot),
                // Everything that made the pane win before: pointer over the pane's
                // rect, and a live mouse-aware child eager to receive it.
                pane_wants_mouse: true,
                ..snap(Some(Region::Pane))
            };
            assert_eq!(
                route_mouse(s, Gesture::Wheel),
                MouseSink::Pager(slot),
                "{slot:?}: wheel must scroll the pager, not the agent behind it"
            );
            assert_eq!(
                route_mouse(s, Gesture::Left),
                MouseSink::FocusAndSelect(slot),
                "{slot:?}: click must select in the pager, not forward to the agent"
            );
        }
    }

    /// With no pager under the pointer the pane keeps click-through and the wheel —
    /// the coverage check must not have stolen the live-pane behaviour.
    #[test]
    fn an_uncovered_pane_still_forwards() {
        let s = MouseSnapshot {
            pane_wants_mouse: true,
            ..snap(Some(Region::Pane))
        };
        assert_eq!(route_mouse(s, Gesture::Wheel), MouseSink::PaneForward);
        assert_eq!(route_mouse(s, Gesture::Left), MouseSink::FocusAndForward);
    }

    /// **Deliberate reversal of what #228 shipped.** That version reasoned that
    /// beside a centred overlay the user still sees the list, so clicking there
    /// should reach it. In practice that read as a POLA break: it let a click
    /// select content in the pane *underneath* a pager the user was reading. An
    /// open modal pager is now the only interacting surface, matching how
    /// `route_input` hands it every key.
    ///
    /// Scoped to `Overlay` on purpose — see
    /// `a_non_modal_pager_leaves_the_rest_of_the_frame_alone`. On the box but off
    /// its text (the border, the title) it swallows; beside the box a left
    /// click closes it — see `a_left_click_beside_a_modal_pagers_box_closes_it`.
    #[test]
    fn a_modal_pager_swallows_input_on_its_box_off_its_text() {
        let s = MouseSnapshot {
            pager_mount: Some(Mount::Overlay), // mounted...
            covering_pager: None,              // ...but not under THIS point
            ..snap(Some(Region::List))
        };
        assert_eq!(route_mouse(s, Gesture::Wheel), MouseSink::Swallow);
        assert_eq!(route_mouse(s, Gesture::Left), MouseSink::Swallow);
    }

    /// A left click beside the modal pager's box closes it, as `q` does, and
    /// does nothing else: the region beneath never hears it. The wheel and a
    /// right click there still do nothing.
    #[test]
    fn a_left_click_beside_a_modal_pagers_box_closes_it() {
        for region in [Region::List, Region::Pane, Region::Status] {
            let s = MouseSnapshot {
                pager_mount: Some(Mount::Overlay),
                beside_modal_pager: true,
                pane_wants_mouse: true,
                ..snap(Some(region))
            };
            assert_eq!(
                route_mouse(s, Gesture::Left),
                MouseSink::ClosePager,
                "{region:?}"
            );
            assert_eq!(
                route_mouse(s, Gesture::Wheel),
                MouseSink::Swallow,
                "{region:?}"
            );
            assert_eq!(
                route_mouse(s, Gesture::Right),
                MouseSink::Swallow,
                "{region:?}"
            );
        }
    }

    /// A question asked over the modal pager keeps it open: the click beside
    /// its box must not put away what the question is about.
    #[test]
    fn a_question_over_a_modal_pager_keeps_it_on_a_click_beside_it() {
        let s = MouseSnapshot {
            pager_mount: Some(Mount::Overlay),
            beside_modal_pager: true,
            is_prompting: true,
            ..snap(Some(Region::List))
        };
        assert_eq!(route_mouse(s, Gesture::Left), MouseSink::Swallow);
    }

    /// A prompt still outranks a covering pager, and middle/right stay spyc's
    /// everywhere — the new precedence must sit below the existing ones.
    #[test]
    fn a_prompt_and_the_spyc_buttons_still_outrank_a_covering_pager() {
        let prompting = MouseSnapshot {
            is_prompting: true,
            covering_pager: Some(PagerSlot::Modal),
            ..snap(Some(Region::Pane))
        };
        assert_eq!(route_mouse(prompting, Gesture::Left), MouseSink::Swallow);

        let covered = MouseSnapshot {
            covering_pager: Some(PagerSlot::Modal),
            ..snap(Some(Region::Pane))
        };
        assert_eq!(route_mouse(covered, Gesture::Middle), MouseSink::Paste);
    }
    /// **A full-frame modal pager is the only interacting surface while it's open.**
    ///
    /// Clicking beside its box used to reach whatever the layout said was
    /// underneath — starting a selection in the pane "under" a pager the user is
    /// reading. Matches how `route_input` hands an Overlay every key. A left
    /// click there closes the pager and reaches nothing else.
    #[test]
    fn a_modal_pager_is_exclusive_even_where_it_does_not_cover() {
        let s = MouseSnapshot {
            pager_mount: Some(Mount::Overlay),
            covering_pager: None, // beside the box, over the pane's rect
            beside_modal_pager: true,
            pane_wants_mouse: true,
            ..snap(Some(Region::Pane))
        };
        assert_eq!(route_mouse(s, Gesture::Left), MouseSink::ClosePager);
        assert_eq!(route_mouse(s, Gesture::Wheel), MouseSink::Swallow);
        // Middle-click still pastes: it targets the pager's own search / jump prompt.
        assert_eq!(route_mouse(s, Gesture::Middle), MouseSink::Paste);
    }

    /// A NON-modal pager stays scoped to its own rect — it must not make the whole
    /// frame inert the way an Overlay does.
    #[test]
    fn a_non_modal_pager_leaves_the_rest_of_the_frame_alone() {
        let s = MouseSnapshot {
            pager_mount: Some(Mount::TopPane),
            covering_pager: None,
            pane_wants_mouse: true,
            ..snap(Some(Region::Pane))
        };
        assert_eq!(route_mouse(s, Gesture::Wheel), MouseSink::PaneForward);
    }
    // ── scroll_streak_step: the sustained-scroll escalation timer ──────────

    fn later(base: std::time::Instant, ms: u64) -> std::time::Instant {
        base.checked_add(std::time::Duration::from_millis(ms))
            .expect("small offset from now")
    }

    /// The headline: a same-direction gesture escalates once it's run past
    /// `ESCALATE_AFTER` — this is the fix for "scrolling is too slow in ^t mode".
    #[test]
    fn a_sustained_same_direction_streak_escalates_after_the_threshold() {
        let t0 = std::time::Instant::now();
        let (s1, esc1) = scroll_streak_step(None, 0, 1, t0);
        assert!(!esc1, "the very first tick must not already be escalated");

        // Each successive gap stays under STREAK_GAP (500ms) so this is one
        // continuous streak, not a series of restarts.
        let (s2, esc2) = scroll_streak_step(Some(s1), 0, 1, later(t0, 400));
        assert!(!esc2, "under the threshold yet");

        let (s3, esc3) = scroll_streak_step(Some(s2), 0, 1, later(t0, 800));
        assert!(!esc3, "still under the threshold");

        let (_, esc4) = scroll_streak_step(Some(s3), 0, 1, later(t0, 1_100));
        assert!(esc4, "past ESCALATE_AFTER in the same direction");
    }

    /// A direction change is a new gesture — it must not inherit the old
    /// streak's elapsed time and escalate immediately.
    #[test]
    fn a_direction_change_restarts_the_streak() {
        let t0 = std::time::Instant::now();
        let (s1, _) = scroll_streak_step(None, 0, 1, t0);
        let (_, escalated_immediately) = scroll_streak_step(Some(s1), 0, -1, later(t0, 1_200));
        assert!(
            !escalated_immediately,
            "reversing direction must restart at the slow speed"
        );
    }

    /// A pause longer than STREAK_GAP is a new gesture too — resuming a scroll
    /// after glancing away shouldn't inherit the old speed either.
    #[test]
    fn a_long_pause_restarts_the_streak() {
        let t0 = std::time::Instant::now();
        let (s1, _) = scroll_streak_step(None, 0, 1, t0);
        // Long enough overall to be past ESCALATE_AFTER, but the GAP since the
        // last tick is what should matter here.
        let gap_tick_at = later(t0, 1_600);
        let (_, escalated) = scroll_streak_step(Some(s1), 0, 1, gap_tick_at);
        assert!(
            !escalated,
            "a stale streak with a big gap must restart, not escalate"
        );
    }

    /// Switching tabs must not hand a fast-scrolled codex tab's escalation to a
    /// DIFFERENT tab the user just switched to.
    #[test]
    fn switching_tabs_restarts_the_streak() {
        let t0 = std::time::Instant::now();
        let (s1, _) = scroll_streak_step(None, 0, 1, t0);
        let (_, escalated) = scroll_streak_step(Some(s1), 1, 1, later(t0, 1_200));
        assert!(
            !escalated,
            "a different tab index must not inherit the streak"
        );
    }

    /// Consecutive fast ticks within the gap keep extending the SAME streak
    /// (not restarting each time) — otherwise a real flick, whose ticks are only
    /// tens of ms apart, would never accumulate enough elapsed time to escalate.
    #[test]
    fn consecutive_fast_ticks_accumulate_toward_escalation() {
        let t0 = std::time::Instant::now();
        let mut streak = None;
        let mut escalated_at = None;
        for i in 0..40 {
            let t = later(t0, i * 30); // a tick every 30ms, like a real flick
            let (s, esc) = scroll_streak_step(streak, 0, 1, t);
            streak = Some(s);
            if esc && escalated_at.is_none() {
                escalated_at = Some(i);
            }
        }
        assert!(
            escalated_at.is_some(),
            "40 ticks at 30ms (1.2s) must cross ESCALATE_AFTER"
        );
    }

    /// The tick count that gates opening a view: it extends within one gesture
    /// and resets on any of the three restart conditions, so "three ticks" means
    /// three ticks of the SAME sustained scroll.
    #[test]
    fn the_tick_count_extends_within_a_gesture_and_resets_across_them() {
        let t0 = std::time::Instant::now();
        let (s1, _) = scroll_streak_step(None, 0, -1, t0);
        assert_eq!(s1.ticks, 1, "a fresh streak starts at one");

        let (s2, _) = scroll_streak_step(Some(s1), 0, -1, later(t0, 30));
        let (s3, _) = scroll_streak_step(Some(s2), 0, -1, later(t0, 60));
        assert_eq!(s3.ticks, 3, "consecutive same-direction ticks accumulate");

        let (reversed, _) = scroll_streak_step(Some(s3), 0, 1, later(t0, 90));
        assert_eq!(reversed.ticks, 1, "a direction change is a new gesture");

        let (after_gap, _) = scroll_streak_step(Some(s3), 0, -1, later(t0, 1_000));
        assert_eq!(after_gap.ticks, 1, "a gap past STREAK_GAP is a new gesture");

        let (other_tab, _) = scroll_streak_step(Some(s3), 1, -1, later(t0, 90));
        assert_eq!(other_tab.ticks, 1, "another tab is a new gesture");
    }

    // ── decide_agent_view_action: the codex ^T auto-open + escalation policy ──

    use crate::config::PaneScrollView;

    /// The DEFAULT behaviour, and the owner's stated preference: closed +
    /// `Native` + a sustained scroll UP opens it. Exactly one toggle send, never
    /// also a scroll this tick — see the doc on `send_agent_view_scroll_keys` for
    /// why not both.
    #[test]
    fn closed_and_native_opens_it_on_a_sustained_scroll_up() {
        assert_eq!(
            decide_agent_view_action(
                AgentViewInputs {
                    is_open: false,
                    toggle_pending: false,
                    escalate: false,
                    at_bottom: false,
                    streak_ticks: OPEN_AFTER_UP_TICKS
                },
                PaneScrollView::Native,
                -1,
            ),
            AgentViewAction::Toggle
        );
    }

    /// The headline: a DOWN gesture never opens the view, however long it runs.
    /// Opening on a down tick landed in the transcript at its bottom, which the
    /// next tick read as at-bottom and closed — an open/close flicker for a
    /// gesture that was only trying to scroll past the end of the live buffer.
    #[test]
    fn closed_and_scrolling_down_never_opens_it() {
        for mode in [PaneScrollView::Native, PaneScrollView::SpycHistory] {
            for ticks in [1, OPEN_AFTER_UP_TICKS, 50] {
                assert_eq!(
                    decide_agent_view_action(
                        AgentViewInputs {
                            is_open: false,
                            toggle_pending: false,
                            escalate: false,
                            at_bottom: false,
                            streak_ticks: ticks
                        },
                        mode,
                        1,
                    ),
                    AgentViewAction::Nothing,
                    "{mode:?} after {ticks} down ticks"
                );
            }
        }
    }

    /// The other half of the gate: a stray up tick or two — a trackpad jitter, a
    /// mis-flick — leaves the pane alone. Only a sustained gesture means it.
    #[test]
    fn closed_and_a_brief_scroll_up_does_not_open_it_yet() {
        for ticks in 1..OPEN_AFTER_UP_TICKS {
            assert_eq!(
                decide_agent_view_action(
                    AgentViewInputs {
                        is_open: false,
                        toggle_pending: false,
                        escalate: false,
                        at_bottom: false,
                        streak_ticks: ticks
                    },
                    PaneScrollView::Native,
                    -1,
                ),
                AgentViewAction::Nothing,
                "{ticks} up ticks"
            );
        }
    }

    /// One flick past the bottom must send the close key ONCE, not once per wheel
    /// tick — codex's close key is a bare `q`, so every extra send types a
    /// character into its composer.
    ///
    /// Models `send_agent_view_scroll_keys`'s per-tick bookkeeping, because that
    /// is where this broke: the decision fn was already right (`Close` needs
    /// `!toggle_pending`), and the caller retired the guard on `is_open` alone.
    /// The child keeps the marker on screen for a tick or two after the view
    /// closes, so that read is stale exactly when the guard matters, and it
    /// erased itself every tick.
    #[test]
    fn one_flick_past_the_bottom_sends_the_close_key_once() {
        let mut pending: Option<PendingViewIntent> = None;
        let mut closes_sent = 0;
        // Five down-ticks while the marker is still up: the close landed, codex's
        // redraw hasn't.
        for _ in 0..5 {
            let is_open = true;
            let action = decide_agent_view_action(
                AgentViewInputs {
                    is_open,
                    // Every tick here is inside TOGGLE_SETTLE.
                    toggle_pending: pending.is_some(),
                    escalate: false,
                    at_bottom: true,
                    streak_ticks: 1,
                },
                PaneScrollView::Native,
                1,
            );
            if matches!(action, AgentViewAction::Close) {
                closes_sent += 1;
                pending = Some(PendingViewIntent::Close);
            }
            if let Some(intent) = pending
                && pending_view_confirmed(intent, is_open)
            {
                pending = None;
            }
        }
        assert_eq!(
            closes_sent, 1,
            "close key sent {closes_sent}× on one flick — each extra one is a `q` in codex's composer"
        );
        // Self-healing: once the redraw drops the marker the guard retires, so a
        // later deliberate close still works.
        assert!(pending_view_confirmed(PendingViewIntent::Close, false));
        assert!(!pending_view_confirmed(PendingViewIntent::Close, true));
    }

    /// The other direction, which the old `if is_open` clear got right and must
    /// keep getting right: an open is confirmed by the marker APPEARING.
    #[test]
    fn an_open_is_confirmed_by_the_marker_appearing() {
        assert!(pending_view_confirmed(PendingViewIntent::Open, true));
        assert!(!pending_view_confirmed(PendingViewIntent::Open, false));
    }

    /// A toggle already in flight (within TOGGLE_SETTLE) must NOT be re-sent —
    /// this is the guard against the open/close flicker a fast multi-tick flick
    /// would otherwise cause, since `^T` is a genuine toggle, not idempotent-open.
    #[test]
    fn closed_with_a_pending_toggle_does_nothing() {
        assert_eq!(
            decide_agent_view_action(
                AgentViewInputs {
                    is_open: false,
                    toggle_pending: true,
                    escalate: false,
                    at_bottom: false,
                    streak_ticks: OPEN_AFTER_UP_TICKS
                },
                PaneScrollView::Native,
                -1,
            ),
            AgentViewAction::Nothing
        );
    }

    /// `Off` never opens anything, pending or not — the second of the owner's
    /// three configurable choices ("have it do nothing").
    #[test]
    fn closed_and_off_does_nothing() {
        for pending in [false, true] {
            assert_eq!(
                decide_agent_view_action(
                    AgentViewInputs {
                        is_open: false,
                        toggle_pending: pending,
                        escalate: false,
                        at_bottom: false,
                        streak_ticks: OPEN_AFTER_UP_TICKS
                    },
                    PaneScrollView::Off,
                    -1,
                ),
                AgentViewAction::Nothing,
                "pending={pending}"
            );
        }
    }

    /// `SpycHistory` — the owner's stated personal preference — mounts spyc's OWN
    /// view instead of touching the agent's, regardless of any pending toggle
    /// (there is none to guard: this mode never sends one). Same up-gesture gate:
    /// mounting a pager over the pane is as disruptive as opening the agent's own.
    #[test]
    fn closed_and_spyc_history_uses_spycs_own_view() {
        for pending in [false, true] {
            assert_eq!(
                decide_agent_view_action(
                    AgentViewInputs {
                        is_open: false,
                        toggle_pending: pending,
                        escalate: false,
                        at_bottom: false,
                        streak_ticks: OPEN_AFTER_UP_TICKS
                    },
                    PaneScrollView::SpycHistory,
                    -1,
                ),
                AgentViewAction::UseSpycHistory,
                "pending={pending}"
            );
        }
    }

    /// Once open, the MODE stops mattering — all three converge on scrolling.
    /// Whatever opened it (auto or the user's own keyboard `^T`), the wheel must
    /// scroll it.
    #[test]
    fn open_always_scrolls_regardless_of_mode() {
        for mode in [
            PaneScrollView::Native,
            PaneScrollView::Off,
            PaneScrollView::SpycHistory,
        ] {
            assert_eq!(
                decide_agent_view_action(
                    AgentViewInputs {
                        is_open: true,
                        toggle_pending: false,
                        escalate: false,
                        at_bottom: false,
                        streak_ticks: 1
                    },
                    mode,
                    1,
                ),
                AgentViewAction::Scroll { fast: false },
                "{mode:?}"
            );
        }
    }

    /// The other headline: open + escalated sends the FAST (page) key — this is
    /// the fix for "scrolling is too slow in ^t mode".
    #[test]
    fn open_and_escalated_scrolls_fast() {
        assert_eq!(
            decide_agent_view_action(
                AgentViewInputs {
                    is_open: true,
                    toggle_pending: false,
                    escalate: true,
                    at_bottom: false,
                    streak_ticks: 1
                },
                PaneScrollView::Native,
                1,
            ),
            AgentViewAction::Scroll { fast: true }
        );
    }
    /// The headline: open, scrolling DOWN, already at the bottom -> close
    /// rather than a no-op scroll. Mode-independent, matching how `Scroll`
    /// already ignores mode once open.
    #[test]
    fn open_at_bottom_scrolling_down_closes() {
        for mode in [
            PaneScrollView::Native,
            PaneScrollView::Off,
            PaneScrollView::SpycHistory,
        ] {
            assert_eq!(
                decide_agent_view_action(
                    AgentViewInputs {
                        is_open: true,
                        toggle_pending: false,
                        escalate: false,
                        at_bottom: true,
                        streak_ticks: 1
                    },
                    mode,
                    1,
                ),
                AgentViewAction::Close,
                "{mode:?}"
            );
        }
    }

    /// Scrolling UP while at the bottom is just... scrolling up. `at_bottom`
    /// only means something for a DOWN gesture.
    #[test]
    fn at_bottom_scrolling_up_still_scrolls() {
        assert_eq!(
            decide_agent_view_action(
                AgentViewInputs {
                    is_open: true,
                    toggle_pending: false,
                    escalate: false,
                    at_bottom: true,
                    streak_ticks: 1
                },
                PaneScrollView::Native,
                -1,
            ),
            AgentViewAction::Scroll { fast: false }
        );
    }

    /// Not at the bottom: scrolling down is just... scrolling down, regardless
    /// of escalation.
    #[test]
    fn not_at_bottom_scrolling_down_still_scrolls() {
        for escalate in [false, true] {
            assert_eq!(
                decide_agent_view_action(
                    AgentViewInputs {
                        is_open: true,
                        toggle_pending: false,
                        escalate,
                        at_bottom: false,
                        streak_ticks: 1
                    },
                    PaneScrollView::Native,
                    1,
                ),
                AgentViewAction::Scroll { fast: escalate },
                "escalate={escalate}"
            );
        }
    }

    /// A close was just sent (still settling): a further down tick that still
    /// reads "open, at bottom" must NOT re-send close — this is the guard
    /// against sending `q` twice while codex's redraw is in flight, mirroring
    /// the open-side toggle-storm guard.
    #[test]
    fn a_pending_settle_suppresses_a_second_close() {
        assert_eq!(
            decide_agent_view_action(
                AgentViewInputs {
                    is_open: true,
                    toggle_pending: true,
                    escalate: false,
                    at_bottom: true,
                    streak_ticks: 1
                },
                PaneScrollView::Native,
                1,
            ),
            AgentViewAction::Scroll { fast: false },
            "must fall through to a harmless scroll key, not re-close"
        );
    }

    /// The regression, end to end over the two halves: a long DOWN flick against
    /// a closed transcript — the user trying to scroll past the bottom of the
    /// live buffer — leaves it closed for every tick. Before the gate the first
    /// tick opened it, the next closed it again, and the pane flashed.
    #[test]
    fn a_long_down_flick_never_opens_a_closed_view() {
        let t0 = std::time::Instant::now();
        let mut streak = None;
        for i in 0..20 {
            let (s, escalate) = scroll_streak_step(streak, 0, 1, later(t0, i * 30));
            streak = Some(s);
            assert_eq!(
                decide_agent_view_action(
                    AgentViewInputs {
                        is_open: false,
                        toggle_pending: false,
                        escalate,
                        at_bottom: false,
                        streak_ticks: s.ticks,
                    },
                    PaneScrollView::Native,
                    1,
                ),
                AgentViewAction::Nothing,
                "down tick {i}"
            );
        }
    }

    /// The complement: an UP flick opens it — but only once the gesture has run
    /// past the gate, not on its first tick.
    #[test]
    fn an_up_flick_opens_a_closed_view_once_past_the_gate() {
        let t0 = std::time::Instant::now();
        let mut streak = None;
        let mut opened_at = None;
        for i in 0..(u64::from(OPEN_AFTER_UP_TICKS) + 2) {
            let (s, escalate) = scroll_streak_step(streak, 0, -1, later(t0, i * 30));
            streak = Some(s);
            let action = decide_agent_view_action(
                AgentViewInputs {
                    is_open: false,
                    toggle_pending: false,
                    escalate,
                    at_bottom: false,
                    streak_ticks: s.ticks,
                },
                PaneScrollView::Native,
                -1,
            );
            if action == AgentViewAction::Toggle && opened_at.is_none() {
                opened_at = Some(s.ticks);
            }
        }
        assert_eq!(
            opened_at,
            Some(OPEN_AFTER_UP_TICKS),
            "opens on the gate's tick, no earlier and no later"
        );
    }

    /// The single-line chrome surfaces hold text and no keyboard focus, so a press
    /// there can only mean "select this". Both of them: the divider carries the tab
    /// bar, where a custom session name is the thing worth copying.
    #[test]
    fn chrome_lines_start_a_selection_rather_than_taking_focus() {
        for region in [Region::Status, Region::Divider, Region::AgentHud] {
            assert_eq!(
                route_mouse(snap(Some(region)), Gesture::Left),
                MouseSink::SelectChrome,
                "{region:?}"
            );
        }
    }

    /// The agent strip is spyc's text under the pane: a press selects it, and
    /// nothing reaches the child, whatever the child asked for.
    #[test]
    fn the_agent_strip_is_never_the_childs() {
        let s = MouseSnapshot {
            pane_wants_mouse: true,
            ..snap(Some(Region::AgentHud))
        };
        assert_eq!(route_mouse(s, Gesture::Left), MouseSink::SelectChrome);
        assert_eq!(route_mouse(s, Gesture::Wheel), MouseSink::Swallow);
        let mut layout =
            App::compute_layout(Rect::new(0, 0, 80, 24), true, 40, StatusPosition::Top);
        let pane = layout.pane.expect("pane_open = true");
        let parts = crate::ui::agent_hud::partition(pane, crate::config::AgentHudMode::Full);
        layout.pane = Some(parts.child);
        layout.agent_hud = parts.strip;
        let strip = parts.strip.expect("a tall pane keeps the strip");
        assert_eq!(region_at(&layout, strip.x, strip.y), Some(Region::AgentHud));
        assert_eq!(
            region_at(&layout, strip.x, strip.y - 1),
            Some(Region::Pane),
            "the row above the strip is still the child's"
        );
    }

    /// A pager over the list still wins: `covering_pager` is checked before the
    /// row-selection arm, so clicking a pager never selects filenames behind it.
    #[test]
    fn a_covering_pager_outranks_row_selection() {
        let s = MouseSnapshot {
            covering_pager: Some(PagerSlot::Top),
            ..snap(Some(Region::List))
        };
        assert_eq!(
            route_mouse(s, Gesture::Left),
            MouseSink::FocusAndSelect(PagerSlot::Top)
        );
    }

    /// The complement of forwarding: a child that ignores mouse reports gets a
    /// spyc-side selection, because nothing else can select its text. This is what
    /// makes copy work inside codex's `^T` transcript overlay.
    #[test]
    fn a_non_mouse_pane_selects_instead_of_merely_focusing() {
        let s = snap(Some(Region::Pane));
        assert!(!s.pane_wants_mouse);
        assert_eq!(route_mouse(s, Gesture::Left), MouseSink::FocusAndSelectPane);
    }

    /// A child that speaks mouse draws its OWN selection (#224); painting ours on
    /// top would double it up, so forwarding still wins.
    #[test]
    fn a_mouse_aware_pane_still_forwards_rather_than_selecting() {
        let s = MouseSnapshot {
            pane_wants_mouse: true,
            ..snap(Some(Region::Pane))
        };
        assert_eq!(route_mouse(s, Gesture::Left), MouseSink::FocusAndForward);
    }

    /// An agent that leaves its drags to spyc gets a held press, not a forwarded
    /// one, and only where forwarding would have gone (#1098): Ctrl still makes
    /// it a plain selection, and a dead or hidden pane is held by no one.
    #[test]
    fn an_agent_pane_holds_a_plain_press_where_it_would_forward() {
        let agent = MouseSnapshot {
            pane_wants_mouse: true,
            pane_selects_drags: true,
            ..snap(Some(Region::Pane))
        };
        assert_eq!(
            route_mouse(agent, Gesture::Left),
            MouseSink::FocusAndHoldPress
        );
        let ctrl = MouseSnapshot {
            force_pane_selection: true,
            ..agent
        };
        assert_eq!(
            route_mouse(ctrl, Gesture::Left),
            MouseSink::FocusAndSelectPane
        );
        let quiet = MouseSnapshot {
            pane_wants_mouse: false,
            ..agent
        };
        assert_eq!(
            route_mouse(quiet, Gesture::Left),
            MouseSink::FocusAndSelectPane
        );
        for (closed, covered) in [(true, false), (false, true)] {
            let s = MouseSnapshot {
                pane_closed: closed,
                has_scroll_pager: covered,
                ..agent
            };
            assert_ne!(route_mouse(s, Gesture::Left), MouseSink::FocusAndHoldPress);
        }
    }

    /// No selecting text off a dead or hidden grid — the same two guards forwarding
    /// uses, for the same reasons.
    #[test]
    fn a_dead_or_covered_pane_is_not_selectable() {
        for (closed, covered) in [(true, false), (false, true)] {
            let s = MouseSnapshot {
                pane_closed: closed,
                has_scroll_pager: covered,
                ..snap(Some(Region::Pane))
            };
            assert_eq!(
                route_mouse(s, Gesture::Left),
                MouseSink::FocusRegion,
                "closed={closed} covered={covered}"
            );
        }
    }
    #[test]
    fn ctrl_override_does_not_select_a_dead_hidden_or_prompt_owned_pane() {
        let base = MouseSnapshot {
            pane_wants_mouse: true,
            force_pane_selection: true,
            ..snap(Some(Region::Pane))
        };
        assert_eq!(
            route_mouse(base, Gesture::Left),
            MouseSink::FocusAndSelectPane
        );
        for blocked in [
            MouseSnapshot {
                pane_closed: true,
                ..base
            },
            MouseSnapshot {
                has_scroll_pager: true,
                ..base
            },
            MouseSnapshot {
                is_prompting: true,
                ..base
            },
            MouseSnapshot {
                region: None,
                ..base
            },
        ] {
            assert!(!matches!(
                route_mouse(blocked, Gesture::Left),
                MouseSink::FocusAndSelectPane | MouseSink::FocusAndForward
            ));
        }
        assert_eq!(
            route_mouse(
                MouseSnapshot {
                    region: Some(Region::List),
                    ..base
                },
                Gesture::Left
            ),
            MouseSink::FocusAndSelectRows(Side::Left)
        );
        assert_eq!(route_mouse(base, Gesture::Wheel), MouseSink::PaneForward);
    }
}
