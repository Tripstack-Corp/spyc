//! The **ViewState** half of the MVU split: render ephemerals and caches,
//! plus the eight types that exist only as its field types — the per-project
//! views, the pager-return slot, the harpoon menu, the image gallery and
//! full-screen view, the chord hint, the visual bell, and the tab-rename
//! scratch.
//!
//! They travel with the fields they describe. Extracted from `app/mod.rs` for
//! the same reason as [`super::runtime`].
//!
//! Fields are `pub(super)`: from here that is the reachability they had as
//! items of `app`, which is what render, the handlers and the loop steps read
//! them through.

use std::path::PathBuf;

use crossterm::event::KeyCode;

use super::{AgentStatusCache, PagerHistory, activity, image_ops, mouse, pane_scroll};
use crate::ui::line_edit::LineEditor;
use crate::ui::list_view::Row;
use crate::ui::pager::PagerView;
use crate::ui::theme::Theme;

/// State for returning to the pager after `v` (edit) exits.
pub(super) enum PagerReturn {
    /// Buffer content: reload from this temp file, then delete it.
    TempFile {
        path: PathBuf,
        title: String,
        scroll: usize,
        mount: crate::ui::pager::Mount,
        pane_scroll: bool,
    },
    /// On-disk file: reopen from the original path.
    SourceFile {
        path: PathBuf,
        scroll: usize,
        mount: crate::ui::pager::Mount,
        pane_scroll: bool,
    },
}

/// State for the harpoon menu overlay (`Hh` / `gh`). Shows the
/// project's harpoon slots and lets the user reorder, delete, or
/// jump while the overlay is open. Keys are intercepted before
/// normal dispatch when `Some`.
pub(super) struct HarpoonMenu {
    /// Cursor row inside the menu (0-based, indexes the *active*
    /// non-empty slots). Clamped to `slots.len() - 1` after each
    /// mutation so deletes never leave it dangling.
    pub(super) cursor: usize,
    /// vim-style `dd` arming: `d` arms, second `d` deletes; any
    /// other key clears it. Avoids accidental deletion from a
    /// single-key slip.
    pub(super) delete_armed: bool,
}

/// The `^a g` image-gallery popup.
///
/// Holds the *received* half (indexed off the agent's transcript) inline, but
/// reads the unsent half from `state.pane.pending_images` by `tab_id` rather
/// than copying it — those are megabytes each, and the popup is a glance.
pub struct ImageGallery {
    /// Which pane tab this gallery belongs to. Pins a late-arriving index so a
    /// tab switch mid-load can't show one agent's images under another's name.
    pub(super) tab_id: String,
    pub(super) request_id: u64,
    pub(super) received: Vec<crate::state::transcript_images::TranscriptImage>,
    /// Where `received` came from, and where an image's bytes are re-read from.
    /// `None` while resolving, or when only unsent images are available.
    pub(super) transcript_path: Option<std::path::PathBuf>,
    pub(super) cursor: usize,
    /// The transcript index is still being built off-thread.
    pub(super) loading: bool,
}

/// A rendered image shown full-screen. Holds the ready-to-blit protocol plus
/// the encoded bytes, so the overlay verbs (`s` save, `y` copy, `b` base64)
/// work without re-rendering, and the [`ImageOrigin`](image_ops::ImageOrigin)
/// that tells them *what* they're acting on. See
/// `docs/archive/MERMAID_PAGER_PLAN.md`.
pub struct ImageView {
    pub(super) protocol: ratatui_image::protocol::Protocol,
    /// The image as it arrived — a mermaid render's PNG, or an image file's own
    /// bytes verbatim (which may be JPEG/GIF/WebP, hence not `png`).
    pub(super) encoded: Vec<u8>,
    /// Extension matching `encoded`'s real format, for `s`.
    pub(super) ext: &'static str,
    /// Natural pixel size, for the footer.
    pub(super) dims: (u32, u32),
    pub(super) origin: image_ops::ImageOrigin,
    /// Whether the current render uses the dark theme — tracked so `c` toggles it.
    pub(super) dark: bool,
    /// Transient verb feedback (e.g. "saved: …"), shown in the overlay footer —
    /// the normal flash area is hidden behind the full-screen image.
    pub(super) flash: Option<String>,
}

/// The which-key chord-hint popup's render data — a chord prefix's title and
/// its continuation rows (`keys → label`). Built in `settle_chord_hint` from
/// `Resolver::continuations` once the hint delay elapses while a chord is still
/// pending, or by `open_menu` for the menu of an object (`menus.rs`); read
/// (never mutated) by `render_chord_hint`.
pub struct ChordHint {
    /// The armed prefix, e.g. `"^a"` or `"g"`.
    pub(super) title: String,
    /// The continuations as the resolver offers them, or an object's rows, so
    /// a click on a row fires what the row's key fires.
    pub(super) entries: Vec<HintEntry>,
    /// `(keys, label)` per entry, e.g. `("z", "zoom pane (toggle fullscreen)")`:
    /// what is drawn and hit-tested. Owned, as a task's row names its number
    /// and a make target's row its target and label.
    pub(super) rows: Vec<(String, String)>,
    /// The lines above the rows: who claimed a menu's entry. The entries that
    /// are on them are the first of `entries`.
    pub(super) head: Vec<super::mouse::chord_hit::head::HeadLine>,
    /// The keys that armed the chord (`g`, `^a`, `Space`), which a row's key
    /// follows when the hint names it; empty for an object's menu, whose rows
    /// carry whole keys.
    pub(super) prefix: &'static str,
    /// An object's menu, which no chord armed and which takes its own keys;
    /// `None` for a chord's popup.
    pub(super) menu: Option<MenuState>,
}

impl ChordHint {
    /// The rows as `chord_hit` lays them out.
    pub(super) fn row_refs(&self) -> Vec<(&str, &str)> {
        self.rows
            .iter()
            .map(|(k, l)| (k.as_str(), l.as_str()))
            .collect()
    }

    /// Whether this is an open pager's menu, whose keys are the pager's.
    pub(super) fn is_pager_menu(&self) -> bool {
        matches!(self.entries.first(), Some(HintEntry::Pager(_)))
    }
}

/// One entry of the which-key popup: what a click on its row, or `Enter` on
/// its highlight, fires.
#[derive(Debug, Clone)]
pub enum HintEntry {
    /// A chord's continuation, or a row of an object's menu: an `Action`.
    Chord(crate::keymap::ChordEntry),
    /// A row of an open pager's menu, fired as the pager's key for it is.
    Pager(super::pager_handler::PagerAction),
    /// A row that runs a `:` command as typing it does: a make menu's target,
    /// or a task's `:fg N`; or one that opens the `:` line holding a command
    /// to finish, as the session's `:name` does. `None` for a row that says
    /// something and runs nothing.
    Command(Option<CommandRow>),
}

/// What a command row runs.
#[derive(Debug, Clone)]
pub enum CommandRow {
    /// A make menu's target, run as `:make <target>` runs it, from its
    /// Makefile's directory.
    Make(super::make_menu::MakeRun),
    /// A `:` command line, dispatched as typed: `fg 2`.
    Typed(String),
    /// A `:` command line opened for editing, as typed but not yet run:
    /// `name SAFFRON_CUMIN`. `Enter` runs it and `Esc` cancels, as on any
    /// `:` line.
    Edit(String),
    /// Go to the tab with this pane id: the agent that claimed a file.
    Agent(String),
}

/// What an object's menu holds beside a chord popup's rows.
#[derive(Debug, Clone, Default)]
pub struct MenuState {
    /// The entry the arrows highlighted, which `Enter` fires: none until an
    /// arrow, or the first match of a make menu's filter.
    pub(super) selected: Option<usize>,
    /// A make menu's targets and the filter typed over them, which its rows
    /// are rebuilt from; `None` in any other menu.
    pub(super) make: Option<super::make_menu::MakeMenu>,
    /// Whether it is a claim mark's: it has no row with a letter for its key,
    /// so `j` and `k` move the highlight.
    pub(super) is_claims: bool,
    /// What its rows act on in the list; `None` in a menu of anything else.
    pub(super) about: Option<super::menus::About>,
}

/// A brief spice-heat border-pulse flash, the visual bell. `start` times the
/// ~half-second decay; `frame` is the animation step advanced in
/// `settle_visual_bell` (a `&mut` settle — the pure draw can't read the clock)
/// so the perimeter pulse can sweep its pepper→ember→orange→spark gradient.
/// `None` on `view.visual_bell` means no flash is active.
#[derive(Clone, Copy, Debug)]
pub struct VisualBell {
    pub(super) start: std::time::Instant,
    pub(super) frame: u64,
}

/// The per-project half of `ViewState` (#99): the pagers open over one
/// project's columns and panes, their history, each column's row cache, the
/// bookkeeping of `ProjectRuntime`'s overlay slots, and the project's MCP
/// context file. Reached only through [`ViewState::project`] /
/// [`ViewState::project_mut`].
pub(super) struct ProjectView {
    /// The top-region / centred pager: `Mount::Overlay` (grep, git-view,
    /// help, command output, file viewers) or `Mount::TopPane` (`D`). Drives
    /// the file-list area or the centred overlay.
    pub(super) pager: Option<PagerView>,
    /// The bottom-region pane-scrollback pager (`^a v`): always
    /// `Mount::LowerPane` + `pane_scroll`. Held in a *separate* slot so it
    /// coexists with a top-region [`Self::pager`] (read a `D` doc up top while
    /// scrolling claude's history below) — they occupy different screen regions
    /// and must not evict each other. The focused-region pager is selected by
    /// [`App::active_pager_mut`]; render draws both independently.
    pub(super) scroll_pager: Option<PagerView>,
    /// The RIGHT column's top-region (`D`) pager in a vertical split: a
    /// `Mount::TopPane` `PagerView`, the dual-overlay twin of [`Self::pager`]
    /// for column `b`. Its own slot so a `D` in `b` coexists with a `D`/`V` in
    /// `a` instead of evicting it. Rendered into `layout.right` by
    /// `render_right_split`. `None` outside a split or when `b` has no `D` open.
    /// (The full-frame modals — grep / git-view / help / `;cmd` output — stay in
    /// the single [`Self::pager`] slot; only the column-scoped `D` mirrors here.)
    pub(super) pager_right: Option<PagerView>,
    /// The right-column pager of a vertical split (the live-reloading preview).
    /// Its **own** slot, like [`Self::scroll_pager`], so it coexists with the
    /// top and bottom region pagers — render draws it into `layout.right`.
    /// `None` until the vsplit keys open a split; it is re-read + re-rendered
    /// off-thread when its `source_path` changes.
    pub(super) right_pager: Option<PagerView>,
    /// A file being read for the split.
    pub(super) beside: Option<super::pager_handler::Beside>,
    /// A file being read for a table that is to be text, or the other way round.
    pub(super) turning: Option<super::pager_handler::Beside>,
    /// A preview an **agent** displaced: `create_worktree(open:true)` /
    /// `open_worktree` put a commander in the right column while the user was
    /// reading there. The right column hosts one thing, so the preview has to
    /// yield — but the user didn't ask for that, so it's set aside with the
    /// split shape it had and comes back when `b` closes. `None` when the user
    /// opened `b` themselves (`^s n` IS the ask) or after a restore.
    pub(super) displaced_preview: Option<(super::state::VSplit, PagerView)>,
    /// What the **user** closed last on the right: a second list, or a preview,
    /// whichever way it closed, or whose place they gave to a `b` of their own.
    /// `^s r` opens it again. It waits for the key, where a
    /// [`Self::displaced_preview`] comes back by itself, and a preview's text may
    /// have been let go of (`App::keep_closed_preview`).
    pub(super) closed_right: Option<super::vsplit::ClosedRight>,
    /// What the right column held, while the `b` opened over it hasn't opened.
    pub(super) before_b: Option<super::navigate::BeforeB>,
    pub(super) pager_history: PagerHistory,
    /// The open `W l` list's rows, which its pager is numbered by.
    pub(super) worktree_list: Option<super::worktree_picker::WorktreeList>,
    /// The times its `W l` lists have found.
    pub(super) worktree_times: super::worktree_picker::LastTimes,
    /// The view `?` was opened from, whose keys lead it: a resize builds it
    /// again while the help itself has the keyboard.
    pub(super) help_from: Option<crate::keymap::view_keys::KeyView>,
    /// Cached `build_rows()` output; invalidated by `list_generation`, and
    /// both columns' by `cached_rows_removal`.
    pub(super) cached_rows: Vec<Row>,
    pub(super) cached_rows_gen: u64,
    /// The question before a delete that was up as the rows were built
    /// (`AppState::removal_up`).
    pub(super) cached_rows_removal: Option<u64>,
    /// Page settle cache key: (list_gen, view_top, cursor, width, height,
    /// marker prefix).
    pub(super) cached_grid_key: (u64, usize, usize, u16, u16, u16),
    /// Where the left column's fixed pages start, measured over `cached_rows`.
    pub(super) pages: crate::ui::list_view::Pages,
    /// The same row cache, grid key and page starts for the **right** column's
    /// second commander (`state.right`), settled independently. Unused (empty /
    /// `MAX` gen) while no second commander is open.
    pub(super) right_cached_rows: Vec<Row>,
    pub(super) right_cached_rows_gen: u64,
    pub(super) right_cached_grid_key: (u64, usize, usize, u16, u16, u16),
    pub(super) right_pages: crate::ui::list_view::Pages,
    /// The marks of the claimed files among each column's cached rows, by
    /// [`super::state::Side`] (`app::claimed_files`).
    pub(super) claim_marks: [super::claimed_files::ClaimMarks; 2],
    /// Whether each column's list has the cell those go in.
    pub(super) claim_cells: [super::claimed_files::ClaimCell; 2],
    pub(super) overlay_awaiting_dismiss: bool,
    /// When the current top overlay's child exits, return to spyc **immediately**
    /// instead of holding the "[process exited — press any key]" frame. Set for
    /// interactive overlays — the `V` editor, the `D` huge-file `$PAGER`, the
    /// in-pager editor — where there's no command output to linger on (you `:q`
    /// and want straight back). Left `false` for `;cmd` / `:`-spawned commands,
    /// whose output the await-dismiss preserves (so `;ls` doesn't flash + vanish).
    pub(super) overlay_auto_dismiss: bool,
    /// Which vsplit column the current `V`/`D` overlay/TopPane-pager lives in
    /// (`None` when no split, or no overlay). The overlay is pinned to the
    /// column it opened from: `top_unit` scopes to it and it stays there even
    /// when `^a l`/`^a h` moves keyboard focus to the other column. Set at open,
    /// cleared at teardown.
    pub(super) overlay_column: Option<super::state::Side>,
    // Module-private (type `PagerReturn` is module-private).
    pub(super) pending_pager_return: Option<PagerReturn>,
    /// This process's MCP context file (`context::process_context_path`).
    pub(super) context_path: PathBuf,
    /// Last context snapshot written to disk — skip the write when the new
    /// snapshot compares equal (avoids serializing just to diff).
    pub(super) last_context: Option<crate::context::SpycContext>,
    /// The context file is stale and should be rewritten (debounced +
    /// typing-burst-guarded).
    pub(super) context_dirty: bool,
}

impl ProjectView {
    /// A project's views before anything is open. `context_dirty` is whether
    /// its context file is written on the first settle.
    pub(super) fn new(context_path: PathBuf, context_dirty: bool) -> Self {
        Self {
            pager: None,
            scroll_pager: None,
            pager_right: None,
            right_pager: None,
            beside: None,
            turning: None,
            displaced_preview: None,
            closed_right: None,
            before_b: None,
            pager_history: PagerHistory::new(),
            worktree_list: None,
            worktree_times: super::worktree_picker::LastTimes::default(),
            help_from: None,
            cached_rows: Vec::new(),
            cached_rows_gen: u64::MAX, // force first build
            cached_rows_removal: None,
            cached_grid_key: (u64::MAX, 0, 0, 0, 0, 0),
            pages: crate::ui::list_view::Pages::default(),
            right_cached_rows: Vec::new(),
            right_cached_rows_gen: u64::MAX, // force first build
            right_cached_grid_key: (u64::MAX, 0, 0, 0, 0, 0),
            right_pages: crate::ui::list_view::Pages::default(),
            claim_marks: <[super::claimed_files::ClaimMarks; 2]>::default(),
            claim_cells: <[super::claimed_files::ClaimCell; 2]>::default(),
            overlay_awaiting_dismiss: false,
            overlay_auto_dismiss: false,
            overlay_column: None,
            pending_pager_return: None,
            context_path,
            last_context: None,
            context_dirty,
        }
    }

    /// Each of the project's views, open or closed, but for one under a help.
    fn views_mut(&mut self) -> impl Iterator<Item = &mut PagerView> {
        let slots = [
            &mut self.pager,
            &mut self.pager_right,
            &mut self.right_pager,
            &mut self.scroll_pager,
        ];
        slots
            .into_iter()
            .flatten()
            .chain(self.displaced_preview.as_mut().map(|(_, view)| view))
            .chain(
                self.closed_right
                    .as_mut()
                    .and_then(super::vsplit::ClosedRight::preview_mut),
            )
            .chain(
                self.before_b
                    .as_mut()
                    .and_then(super::navigate::BeforeB::preview_mut),
            )
            .chain(self.pager_history.iter_mut())
    }

    /// Do `what` to each view, wherever it is kept, under a help too.
    fn each_view(&mut self, mut what: impl FnMut(&mut PagerView)) {
        for view in self.views_mut() {
            what(view);
            if let Some(covered) = view.covered.as_deref_mut() {
                what(covered);
            }
        }
    }

    /// The view that load `id` fills, wherever it is kept, under a help too.
    pub(super) fn view_of_load(&mut self, id: u32) -> Option<&mut PagerView> {
        self.view_that(|view| view.loading.as_ref().is_some_and(|l| l.id == id))
    }

    /// The first view that `is_it`, wherever it is kept, under a help too.
    fn view_that(&mut self, is_it: impl Fn(&PagerView) -> bool) -> Option<&mut PagerView> {
        self.views_mut().find_map(|view| {
            if is_it(view) {
                Some(view)
            } else {
                view.covered.as_deref_mut().filter(|view| is_it(view))
            }
        })
    }

    /// The claim marks of `side`'s rows, as last settled; `None` while its list
    /// has no cell for them.
    pub(super) fn claims_of(
        &self,
        side: super::state::Side,
    ) -> Option<&[Option<crate::ui::list_view::ClaimMark>]> {
        let cell = self.claim_cells[side as usize].is_on();
        cell.then(|| self.claim_marks[side as usize].rows())
    }
}

/// MVU end-state: the **ViewState** cluster — render ephemerals + derived
/// caches + UI-layer state. Pure of OS handles (those live in [`Runtime`]) and
/// of domain state (that lives in `AppState`). Owned by `App` as a disjoint
/// field; handlers reach it via `self.view.…`.
#[allow(clippy::struct_excessive_bools)]
pub struct ViewState {
    /// Every open project's views, keyed by id. The active one's are reached
    /// through [`Self::project`] / [`Self::project_mut`], and every one's
    /// context file through [`Self::context_paths`].
    pub(super) projects: std::collections::HashMap<super::state::ProjectId, ProjectView>,
    /// Which of `projects` the active-project accessors resolve to. Tracks
    /// `AppState::active`.
    pub(super) active: super::state::ProjectId,
    /// How many views were ever closed, which tells the older of two.
    pub(super) next_closed: u64,
    /// The texts closed previews let go of, which the next pass drops off the
    /// loop (`App::settle_closed_views`).
    pub(super) texts_let_go: Vec<PagerView>,
    /// Whether to fade the inactive split column / list (the focus dim). On by
    /// default; toggled by `^a d` for users who prefer both columns bright.
    pub(super) dim_inactive: bool,
    /// Set when a preview-file change arrived while an off-thread reload was
    /// already in flight (`kick_preview_reload`); the reload's drain re-kicks
    /// once so the FINAL save is the one rendered. Main-thread-only — set in the
    /// fs ingest, read+cleared in `apply_preview_reloads` — so a plain `bool`.
    pub(super) preview_dirty: bool,
    /// Who claimed which file, and the cursor's (`app::claimed_files`).
    pub(super) claimed_files: super::claimed_files::ClaimedFiles,
    /// Full-screen image overlay (the pager `i` key): a rendered diagram/image
    /// blitted over everything until dismissed (q/Esc), with its own verbs
    /// (`s`/`Y`/`o`/…). `None` when nothing is being viewed. Set by
    /// `apply_image_outcomes`. Graphics terminals only. See
    /// `docs/archive/MERMAID_PAGER_PLAN.md`.
    pub(super) image_view: Option<ImageView>,
    /// The `^a g` gallery popup, when open.
    pub(super) image_gallery: Option<ImageGallery>,
    pub(super) image_gallery_epoch: u64,
    /// The previews of images pasted and not sent (`app::paste_preview`).
    pub(super) paste_previews: super::paste_preview::PastePreviews,
    pub(super) pager_pending_bracket: Option<char>,
    /// True after a bare `z` in the pager — the vim fold prefix, awaiting
    /// `a` / `R` / `M`. Its own flag rather than a second use of
    /// `pager_pending_bracket`, so a `z` can never be answered by a `]`.
    pub(super) pager_pending_z: bool,
    pub(super) pager_was_open: bool,
    /// This turn's input went to a pager, so a status-bar flash raised while
    /// running its effects belongs in the pager instead (#166). Consumed at
    /// loop bottom by `relocate_flash_into_pager`.
    pub(super) input_went_to_pager: bool,
    /// How many inputs the reader had sent as the last program took the
    /// terminal: what of them the loop has yet to take was typed before it,
    /// and is dropped (`proc::typed`).
    pub(super) typed_before_program: u64,
    /// Per-file scroll memory for the pager (loaded once at startup;
    /// see [`super::state::pager_positions`]).
    pub(super) pager_positions: crate::state::pager_positions::PagerPositions,
    /// Colour/style overrides.
    pub(super) theme: Theme,
    /// One-shot full buffer clear/redraw request.
    pub(super) needs_full_repaint: bool,
    /// The copy last asked for that waits for its file: gone once its view is.
    pub(super) asked_copy: Option<std::sync::Weak<()>>,
    /// A frame held while the terminal took the last one (#2188), drawn once
    /// it has (`App::settle_terminal`).
    pub(super) frame_owed: bool,
    /// The full repaint the owed frame holds (`App::frame_waits`), asked
    /// for again when it is drawn.
    pub(super) clear_owed: bool,
    /// Last terminal-window title emitted (OSC 2 dedup). `None` forces
    /// a re-emit on next draw.
    pub(super) last_term_title: Option<String>,
    /// Bumped when the config dirs must be sent to the watch worker again
    /// though their list is the same: one has just been made (`sync_watch`).
    pub(super) config_watch_gen: u64,
    /// The config files as last read, and as last heard of (`settle_config`).
    pub(super) config_reads: super::config::ConfigReads,
    // --- The remaining UI-layer ephemerals + activity counters ---
    /// Active harpoon menu overlay (interactive: reorder, delete, jump).
    // Module-private (type `HarpoonMenu` is module-private).
    pub(super) harpoon_menu: Option<HarpoonMenu>,
    /// The agent `Space !` last went to, by pane id, and its place in the
    /// order: where the next press goes on from while the user is still there.
    pub(super) attention_last: Option<(String, super::attention::WaitKey)>,
    /// The which-key chord-hint popup, once the hint delay has elapsed while a
    /// chord is still armed. `None` when no popup is showing (set in
    /// `settle_chord_hint`, cleared the moment the chord resolves/cancels).
    pub(super) chord_hint: Option<ChordHint>,
    /// When the chord-hint popup is due to appear (set on a pending chord in
    /// `handle_key`, consumed by `settle_chord_hint`). `None` when no chord is
    /// arming a popup. Distinct from `chord_hint` so the timer and the shown
    /// popup are tracked independently.
    pub(super) chord_hint_due: Option<std::time::Instant>,
    /// Active Quick Select picker (`^a u`).
    pub(super) quick_select: Option<crate::pane::quick_select::QuickSelect>,
    /// `dd` arming for the graveyard view: what the first `d` was typed on, which
    /// the second deletes.
    pub(super) graveyard_pending_d: Option<super::graveyard::HalfPurge>,
    /// `gg` arming for the graveyard view (jump to top).
    pub(super) graveyard_pending_g: bool,
    /// TTL cache for the active pane's status-line session short-id.
    // Module-private (type `AgentStatusCache` is module-private); the
    // `app::*` descendant modules still reach it via `self.view.…`.
    pub(super) agent_status_cache: Option<AgentStatusCache>,
    pub(super) pending_history_pick: Option<LineEditor>,
    /// Which history `pending_history_pick` edits, set with it.
    pub(super) history_pick_kind: super::session::EditedHistory,
    /// What the prompt a history popup was opened from was opened on.
    pub(super) history_asked_on: Option<Box<super::state::folder::AskedOn>>,
    /// Snapshot of jump-history entries for the `J`-prompt popup.
    pub(super) pending_jump_history: Option<Vec<String>>,
    pub(super) history_pending_g: bool,
    /// Pending `g` in pane scroll mode (`gg`/`gf`/`gF`).
    pub(super) scroll_pending_g: bool,
    /// Whether the MCP socket server is running.
    pub(super) mcp_running: bool,
    /// When a focus-switch chord completed and its last key, till another key
    /// comes or that one is let go: its repeats are dropped.
    pub(super) focus_chord_completed: Option<(std::time::Instant, KeyCode)>,
    /// The answer to the question whether to connect an agent, while its key
    /// may still be down, and when it was last pressed.
    pub(super) held_answer: Option<(super::key_dispatch::HeldAnswer, std::time::Instant)>,
    /// The last keys typed, for a question that takes a yes only from still hands.
    pub(super) last_keys: super::file_ops::still::LastKeys,
    /// Keys whose press spyc took (a chord's keys, a binding's), not yet let
    /// go: their releases are spyc's too, never a program's.
    pub(super) keys_spyc_took: Vec<KeyCode>,
    /// Activity monitor (`A`): the overlay visibility toggle. The counters
    /// themselves live in [`activity::ActivityMonitor`] (`self.view.activity`).
    pub(super) show_activity: bool,
    /// How the activity overlay paints (`:activity transparent|solid`).
    pub(super) activity_style: activity::HudStyle,
    /// Activity-monitor counters: live/snapshot double-buffer + peaks + proc
    /// stats. See [`activity::ActivityMonitor`].
    pub(super) activity: activity::ActivityMonitor,
    /// Forward timestamp for the keystroke→echo latency peak, measured against
    /// the next active-pane output.
    pub(super) pane_send_at: Option<std::time::Instant>,
    /// `App::run` process start (activity-monitor uptime).
    pub(super) started_at: std::time::Instant,
    /// The agent-activity "spicy pulse" animation frame, advanced in
    /// `settle_agent_activity` (a `&mut` settle point — render is pure and
    /// can't read the clock) while ≥1 agent tab is Working. The pure draw maps
    /// it to a warm heat colour for the per-tab dot.
    pub(super) agent_anim_frame: u64,
    /// The status bar pepper's simmer frame while spyc cooks
    /// ([`super::cooking`]), advanced by `settle_cooking`; `None` while
    /// nothing has cooked past its grace.
    pub(super) cooking_frame: Option<u64>,
    /// Active spice-heat border-pulse flash (the visual bell), or `None`.
    /// Started by `settle_agent_activity` on a Blocked/Done transition when
    /// `[notify].visual` is set (on by default); advanced + cleared by
    /// `settle_visual_bell`. The pure draw reads it to paint the perimeter ring
    /// — armed only on a transition, so idle panes never touch it.
    pub(super) visual_bell: Option<VisualBell>,
    /// Process-lifetime constants for the activity HUD, snapshotted ONCE at
    /// construction so the pure `&self` render pass never reads the OS / env
    /// per frame (the render-purity contract): the pid (for `sample`/lldb),
    /// the terminal's `$TERM`, and its truecolor capability, which follows
    /// [`Self::color_depth`]; the others don't change after startup.
    pub(super) hud_pid: u32,
    pub(super) hud_term: String,
    pub(super) hud_truecolor: bool,
    /// Resolved colour depth for the terminal spyc draws on (CLI `--color` >
    /// `[layout] color_depth` > auto: its `$COLORTERM`, else its answer), set
    /// by [`Self::set_colours`]. When not `TrueColor`, the per-frame
    /// render downgrades every `Color::Rgb` to the nearest 256-colour index
    /// so terminals that can't parse 24-bit SGR (old GNU screen) still get
    /// colours. `hud_truecolor` is derived from this — they never disagree.
    pub(super) color_depth: crate::ui::color_depth::ColorDepth,
    /// Whether the terminal spyc draws on asked for no colour (`$NO_COLOR`,
    /// with no depth named): while the theme is mono, a frame has none, a
    /// pane's program included ([`Self::settle_colours`]).
    pub(super) no_colour: bool,
    /// `--color`, by which the depth is resolved again for each terminal that
    /// attaches to spyc's own jar (#2234).
    pub(super) cli_color: crate::config::ColorMode,
    /// Whether what spyc sends its terminal goes over SSH. Drives the
    /// `desktop_via = "auto"` routing (OSC-9, client-side, over SSH; the OS
    /// notifier locally) and the clipboard's, so the pure
    /// `notification_for_transition` never reads env. From spyc's own
    /// `$SSH_CONNECTION`/`$SSH_TTY`/`$SSH_CLIENT` at start
    /// ([`Self::ssh_at_start`]); in spyc's own jar, from the terminal attached
    /// now (`app::proc`).
    pub(super) is_ssh: bool,
    /// Whether spyc itself started over SSH.
    pub(super) ssh_at_start: bool,
    /// The reader's time zone, for the agent strip's plan resets in clock time.
    /// UTC here, so tests never depend on the machine's zone; the live app takes
    /// the system's at startup and `settle_agent_hud` keeps it current.
    pub(super) local_tz: jiff::tz::TimeZone,
    /// Tab-completion / cycle state.
    // Module-private (type `TabState` is module-private).
    pub(super) tab_state: Option<TabState>,
    /// Scroll throttle: when the last arrow a wheel may have sent was taken
    /// in, and which.
    pub(super) scroll_last: Option<(std::time::Instant, KeyCode)>,
    /// A forwarded mouse press is awaiting its release.
    ///
    /// Set when a button press is delivered to the pane's child, cleared when the
    /// matching release is. Keyed on "did the press go to the child" rather than on
    /// where the pointer is now, which is what makes the pairing exact: a press
    /// that moved the file-list focus must not produce a release for the child, and
    /// a press the child DID receive must get its release even if the pointer left
    /// the pane first. Children track button state — claude fires its click on the
    /// release — so both an unpaired and a missing release misbehave.
    ///
    /// Holds the id of the tab that took the press: its release goes to that
    /// tab alone, and is dropped if the tab has gone or is no longer shown.
    pub(super) mouse_press_forwarded: Option<String>,
    /// A left press landed on a pager and a spyc-side text selection owns the
    /// drag until the button comes up.
    ///
    /// The exact counterpart of `mouse_press_forwarded`, and mutually exclusive
    /// with it: a gesture belongs to whoever received its press. Without this, a
    /// drag begun on a pager would fall through to the child-forwarding path and
    /// start typing mouse reports into the agent mid-selection.
    ///
    /// Which surface owns the in-flight drag.
    ///
    /// Holds the target so the drag keeps addressing the surface it STARTED in even
    /// if the pointer wanders elsewhere — a selection that retargeted mid-drag would
    /// extend against the wrong buffer's indices. For a pager that's the slot, not
    /// the mount, because a mount can't tell `view.pager` from `view.right_pager`.
    pub(super) mouse_selection: Option<mouse::MouseDragTarget>,
    /// The project label held down while `mouse_selection` is
    /// [`mouse::MouseDragTarget::Project`].
    pub(super) project_drag: Option<mouse::ProjectDrag>,
    /// The tab label held down while `mouse_selection` is
    /// [`mouse::MouseDragTarget::Tab`].
    pub(super) tab_drag: Option<mouse::TabDrag>,
    /// A file-list row selection, kept after the drag ends so the highlight
    /// persists and a follow-up yank can still find it (same contract as the
    /// pager's charwise selection).
    pub(super) list_selection: Option<mouse::ListSelection>,
    /// A spyc-side charwise selection over the pane's visible grid, for a child
    /// with a spyc-owned drag — `(anchor, focus)` in SCREEN coordinates,
    /// unordered so a backwards drag keeps its direction.
    ///
    /// The held snapshot stabilizes its grid while dragging. After release the
    /// live grid resumes, and a highlight is drawn only over the copied text.
    /// Pane output or new input retires the released selection.
    pub(super) pane_selection: Option<((u16, u16), (u16, u16))>,
    /// Holds the drag grid and validates the released highlight; the child keeps running.
    pub(super) pane_selection_snapshot: Option<mouse::PaneSelectionSnapshot>,
    /// A charwise selection over one of the single-line chrome surfaces (the status
    /// bar, the pane divider/tab line) — the row and an unordered column pair.
    pub(super) chrome_selection: Option<mouse::ChromeSelection>,
    /// The last press on a chrome row: which row, and when. The whole state a
    /// double-click needs — see [`mouse::is_double_click`]. Not reset on release,
    /// because the second press of the pair arrives after one.
    pub(super) last_chrome_click: Option<(u16, std::time::Instant)>,
    /// The last press on a file row: its column, its path and when. A path, not
    /// a row index, so a row that a refresh or a `chdir` put in the clicked
    /// one's place starts a fresh click.
    pub(super) last_list_click:
        Option<(super::state::Side, std::path::PathBuf, std::time::Instant)>,
    /// What each chrome row actually rendered this frame, for a mouse copy.
    ///
    /// `RefCell` because the draw pass is `&self` and this is the renderer recording
    /// what it drew — the same role (and the same reason) as `PagerView`'s
    /// `last_content_area` / `last_body_w` `Cell`s. It holds the DRAWN line, not the
    /// semantic segments: a selection maps screen COLUMNS back to characters, and
    /// only the drawn line has the width-driven truncation the user is looking at.
    pub(super) chrome_rows: std::cell::RefCell<Vec<mouse::ChromeRow>>,
    /// Where the status bar's segments were drawn this frame, for a click on
    /// one: recorded by the renderer as `chrome_rows` is, from the pass that
    /// laid the bar out. `None` while the bar isn't drawn.
    pub(super) status_row: std::cell::RefCell<Option<mouse::StatusRow>>,
    /// Where the divider names the chords for the active tab's held lines this
    /// frame, for a click on one. Recorded by the renderer as `chrome_rows` is;
    /// empty while none are held.
    pub(super) held_chords: std::cell::RefCell<Vec<super::held_lines::HeldChordSpan>>,
    /// Where the background tasks' indicator was drawn this frame, for a
    /// click on it: the divider's task tags, or the status bar's `bg:` when
    /// no pane is open. Recorded by the renderer as `chrome_rows` is; `None`
    /// while neither is drawn.
    pub(super) tasks_indicator: std::cell::RefCell<Option<mouse::TasksIndicator>>,
    /// Where the open confirm's answers were drawn this frame, for a click on
    /// one: the prompt row's `y` and `n`, or a consent pop-up's. Recorded by
    /// the renderer as `chrome_rows` is; empty while none is drawn.
    pub(super) confirm_choices: std::cell::RefCell<Vec<mouse::ChoiceSpan>>,
    /// A sustained same-direction wheel-scroll gesture over an agent's own view
    /// (today: codex's `^T`), tracked so a long one can escalate to a page-sized
    /// step and so a short one can't open the view by accident — see
    /// `App::send_agent_view_scroll_keys`. `None` outside a gesture.
    pub(super) pane_scroll_streak: Option<mouse::PaneScrollStreak>,
    /// Set right after spyc sends an agent's `transcript_toggle_key` or
    /// `transcript_close_key`, so a fast follow-up wheel tick — arriving before the
    /// child has redrawn — doesn't act on the STALE screen and send the same key
    /// again. Retired once a scrape confirms the send landed, which is
    /// direction-specific (`mouse::pending_view_confirmed`: marker present for an
    /// `Open`, absent for a `Close`), or after `TOGGLE_SETTLE` if it never does
    /// (self-healing rather than stuck refusing to retry).
    pub(super) pane_view_sent: Option<(std::time::Instant, mouse::PendingViewIntent)>,
    /// Whether an agent-transcript scrollback (`^a v`) renders the agent's
    /// tool-use / tool-result lines. `t` toggles it; the transcript is
    /// re-rendered with the new value. Session-scoped (persists across
    /// re-opens), defaults to shown.
    pub(super) transcript_show_tool_calls: bool,
    /// Whether a scrollback shows its transcript's times. `c` toggles it on
    /// the view in front, and every scrollback mounted after takes it, so a
    /// reload (`r`, `t`) keeps the choice. Session-scoped, defaults to shown.
    pub(super) transcript_show_times: bool,
    /// Whether pagers show their outline and how wide, where the user said so:
    /// for every pager until spyc quits.
    pub(super) outline_by_hand: super::pager_handler::OutlineByHand,
    /// The scrollback source the user flipped to with `T`, and the pane tab id it
    /// was flipped on — ids are stable and never reused, so another tab's `^a v`
    /// can't inherit this choice. Outlives a re-open (`r` reloads the flipped
    /// source) and is dropped when the scrollback closes, which is the whole life
    /// of the view the flip was made in. `None` = whatever
    /// `decide_scroll_source` picks.
    pub(super) scroll_source_override: Option<(String, pane_scroll::ScrollSourcePick)>,
    /// Cached terminal dimensions (columns, rows). Read once at startup via
    /// `crossterm::terminal::size()` and refreshed on every `Event::Resize` in
    /// `handle_resize`. Handlers read this instead of calling `terminal::size()`
    /// inline, which avoids the repeated syscall and keeps them OS-call-free.
    pub(super) term_size: (u16, u16),
}

impl ViewState {
    /// Do `what` to each pager view of each project, wherever it is kept.
    pub(super) fn each_pager(&mut self, mut what: impl FnMut(&mut PagerView)) {
        for project in self.projects.values_mut() {
            project.each_view(&mut what);
        }
    }

    /// The pager of capture `id`, whichever project it is in and wherever it
    /// is kept there; `None` once it is closed.
    pub(super) fn view_of_capture(&mut self, id: u32) -> Option<&mut PagerView> {
        self.projects
            .values_mut()
            .find_map(|project| project.view_that(|view| view.capture == Some(id)))
    }

    /// Draw with `colours` from the next frame on, for the terminal that
    /// attached. `C`'s choice stands unless this terminal's `$NO_COLOR` says
    /// other than the last one's.
    pub(super) const fn set_colours(&mut self, colours: crate::ui::color_depth::Colours) {
        self.color_depth = colours.depth;
        self.hud_truecolor = matches!(colours.depth, crate::ui::color_depth::ColorDepth::TrueColor);
        if self.no_colour != colours.none {
            self.no_colour = colours.none;
            self.theme.mono = colours.none;
        }
    }

    /// Bring the drawn frame's colours to what the terminal takes: its depth,
    /// or none under `$NO_COLOR` until `C` turns them on.
    pub(super) fn settle_colours(&self, buf: &mut ratatui::buffer::Buffer) {
        if self.draws_no_colour() {
            crate::ui::color_depth::strip_buffer(buf);
        } else {
            crate::ui::color_depth::downgrade_buffer(buf, self.color_depth);
        }
    }

    const fn draws_no_colour(&self) -> bool {
        self.no_colour && self.theme.mono
    }

    /// Whether what [`Self::settle_colours`] leaves of a cell still shows an
    /// image sent by `protocol`: Kitty's cells name it by a 24-bit colour, half
    /// blocks are its colours, and the others send it whole.
    pub(super) fn shows_image_colours(
        &self,
        protocol: ratatui_image::picker::ProtocolType,
    ) -> bool {
        use ratatui_image::picker::ProtocolType;
        match protocol {
            ProtocolType::Iterm2 | ProtocolType::Sixel => true,
            ProtocolType::Halfblocks => !self.draws_no_colour(),
            ProtocolType::Kitty => {
                !self.draws_no_colour()
                    && self.color_depth == crate::ui::color_depth::ColorDepth::TrueColor
            }
        }
    }

    /// Where a frame has no colour, tell the marks of the program just drawn in
    /// `area` from the background it paints its screen with.
    pub(super) fn part_ground(
        &self,
        buf: &mut ratatui::buffer::Buffer,
        area: ratatui::layout::Rect,
    ) {
        if self.draws_no_colour() {
            crate::ui::color_depth::part_ground(buf, area);
        }
    }

    /// Build the initial ViewState around `active`'s `ProjectView`.
    /// `theme`/`context_path` are the only caller-specific values;
    /// `context_dirty` (write-context-on-startup) and `mcp_running` differ
    /// between the live app (`true` / actual) and the test harness (`false` /
    /// `false`). Everything else starts empty.
    pub(super) fn new(
        theme: Theme,
        context_path: PathBuf,
        context_dirty: bool,
        mcp_running: bool,
        colours: crate::ui::color_depth::Colours,
        active: super::state::ProjectId,
    ) -> Self {
        use crate::ui::color_depth::ColorDepth;
        let mut projects = std::collections::HashMap::new();
        projects.insert(active, ProjectView::new(context_path, context_dirty));
        let theme = Theme {
            mono: theme.mono || colours.none,
            ..theme
        };
        Self {
            projects,
            active,
            next_closed: 0,
            texts_let_go: Vec::new(),
            dim_inactive: true,
            preview_dirty: false,
            claimed_files: super::claimed_files::ClaimedFiles::default(),
            image_view: None,
            image_gallery: None,
            image_gallery_epoch: 0,
            paste_previews: super::paste_preview::PastePreviews::default(),
            pager_pending_bracket: None,
            pager_pending_z: false,
            pager_was_open: false,
            input_went_to_pager: false,
            typed_before_program: 0,
            scroll_source_override: None,
            pager_positions: crate::state::pager_positions::PagerPositions::load(),
            theme,
            needs_full_repaint: false,
            asked_copy: None,
            frame_owed: false,
            clear_owed: false,
            last_term_title: None,
            config_watch_gen: 0,
            config_reads: super::config::ConfigReads::default(),
            harpoon_menu: None,
            attention_last: None,
            chord_hint: None,
            chord_hint_due: None,
            quick_select: None,
            graveyard_pending_d: None,
            graveyard_pending_g: false,
            agent_status_cache: None,
            pending_history_pick: None,
            history_pick_kind: super::session::EditedHistory::Shell,
            history_asked_on: None,
            pending_jump_history: None,
            history_pending_g: false,
            scroll_pending_g: false,
            mcp_running,
            // Set from the `App::new` arg in bootstrap; the test harness never
            // writes client configs, so the default is fine there.
            focus_chord_completed: None,
            held_answer: None,
            last_keys: super::file_ops::still::LastKeys::default(),
            keys_spyc_took: Vec::new(),
            show_activity: false,
            activity_style: activity::HudStyle::default(),
            activity: activity::ActivityMonitor::new(std::time::Instant::now()),
            pane_send_at: None,
            started_at: std::time::Instant::now(),
            agent_anim_frame: 0,
            cooking_frame: None,
            visual_bell: None,
            hud_pid: std::process::id(),
            hud_term: std::env::var("TERM").unwrap_or_else(|_| "?".to_string()),
            // Derived from the resolved depth, not a second COLORTERM read, so the
            // HUD's "truecolor" line and the gradient path always match what we
            // actually emit (forcing `--color 256` also disables the RGB gradient).
            hud_truecolor: colours.depth == ColorDepth::TrueColor,
            color_depth: colours.depth,
            no_colour: colours.none,
            cli_color: crate::config::ColorMode::default(),
            is_ssh: started_over_ssh(),
            ssh_at_start: started_over_ssh(),
            local_tz: jiff::tz::TimeZone::UTC,
            // `setup_terminal` starts us in 1007 alternate-scroll, so the
            // terminal is NOT in real mouse reporting yet. `settle_mouse_mode`
            // turns it on at the first loop bottom if config asks for it.
            tab_state: None,
            scroll_last: None,
            mouse_press_forwarded: None,
            mouse_selection: None,
            project_drag: None,
            tab_drag: None,
            list_selection: None,
            pane_selection: None,
            pane_selection_snapshot: None,
            chrome_selection: None,
            chrome_rows: std::cell::RefCell::new(Vec::new()),
            status_row: std::cell::RefCell::new(None),
            held_chords: std::cell::RefCell::new(Vec::new()),
            tasks_indicator: std::cell::RefCell::new(None),
            confirm_choices: std::cell::RefCell::new(Vec::new()),
            last_chrome_click: None,
            last_list_click: None,
            pane_scroll_streak: None,
            pane_view_sent: None,
            transcript_show_tool_calls: true,
            transcript_show_times: true,
            outline_by_hand: super::pager_handler::OutlineByHand::default(),
            term_size: crossterm::terminal::size().unwrap_or((80, 24)),
        }
    }

    /// Project `id`'s views, opened beside the others.
    pub(super) fn insert_project(&mut self, id: super::state::ProjectId, view: ProjectView) {
        self.projects.insert(id, view);
    }

    /// Project `id`'s views, taken out as the project closes.
    pub(super) fn remove_project(&mut self, id: super::state::ProjectId) -> Option<ProjectView> {
        self.projects.remove(&id)
    }

    /// The active project's views (pagers, row caches, context file).
    /// `active` always names an entry: the project being switched to, or
    /// served, is open.
    pub(super) fn project(&self) -> &ProjectView {
        self.projects
            .get(&self.active)
            .expect("active always names a live project")
    }

    /// Mutable twin of [`Self::project`].
    pub(super) fn project_mut(&mut self) -> &mut ProjectView {
        Self::project_in(&mut self.projects, self.active)
    }

    /// The view of project `id`, in view or not, while it's open.
    pub(super) fn project_by_id(&self, id: super::state::ProjectId) -> Option<&ProjectView> {
        self.projects.get(&id)
    }

    /// Mutable twin of [`Self::project_by_id`].
    pub(super) fn project_by_id_mut(
        &mut self,
        id: super::state::ProjectId,
    ) -> Option<&mut ProjectView> {
        self.projects.get_mut(&id)
    }

    /// Every open project's context file.
    pub(super) fn context_paths(&self) -> impl Iterator<Item = &std::path::Path> {
        self.projects.values().map(|p| p.context_path.as_path())
    }

    /// Where each `b` is that another is opening over, by project.
    pub(super) fn covered_folders(
        &self,
    ) -> impl Iterator<Item = (super::state::ProjectId, std::path::PathBuf)> {
        self.projects.iter().filter_map(|(id, project)| {
            let folder = project.before_b.as_ref()?.folder()?;
            Some((*id, folder.to_path_buf()))
        })
    }

    /// [`Self::project_mut`] borrowing only the `projects` field, for a caller
    /// that holds another `ViewState` field at the same time — a method
    /// borrows all of `self`. `active_pager_mut!` is the one that needs it.
    pub(super) fn project_in(
        projects: &mut std::collections::HashMap<super::state::ProjectId, ProjectView>,
        active: super::state::ProjectId,
    ) -> &mut ProjectView {
        projects
            .get_mut(&active)
            .expect("active always names a live project")
    }

    /// The top pager and the history editor together: the history popup
    /// drives both, and two accessor calls would each borrow all of `self`.
    pub(super) fn top_pager_and_history_pick_mut(
        &mut self,
    ) -> (Option<&mut PagerView>, Option<&mut LineEditor>) {
        let project = Self::project_in(&mut self.projects, self.active);
        (project.pager.as_mut(), self.pending_history_pick.as_mut())
    }
}

/// State for Tab-completion cycling. Tracks the original buffer, the
/// computed completions, and which one is currently filled in.
pub(super) struct TabState {
    /// Buffer content when the first Tab was pressed.
    pub(super) original_buf: String,
    /// Shell command prefix (e.g., "ls " for `!ls ~/Do<tab>`), empty for J prompt.
    pub(super) buf_prefix: String,
    /// Path prefix up to the last `/` in the typed word (e.g., "~/").
    pub(super) word_base: String,
    /// Matched file/dir names (e.g. `Documents/`, `Downloads/`).
    pub(super) matches: Vec<String>,
    /// 0 = list was just shown (first Tab). 1+ = cycling through matches.
    pub(super) cycle_index: usize,
}

/// Whether this process runs over SSH, by its environment.
fn started_over_ssh() -> bool {
    std::env::var_os("SSH_CONNECTION").is_some()
        || std::env::var_os("SSH_TTY").is_some()
        || std::env::var_os("SSH_CLIENT").is_some()
}
