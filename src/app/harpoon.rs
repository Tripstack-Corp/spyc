//! Harpoon: project-local quick-mark bookmarks (`Ha`/`Hx`/`H<n>`) and the
//! harpoon menu overlay. Extracted verbatim from `app/mod.rs` (the
//! impl-extraction sweep), same child-module `impl App` pattern. The
//! append/remove/jump/open-menu entry points + the menu key handler are
//! `pub` (called from `actions` / `key_dispatch`); `harpoon_cursor_path` is
//! an internal helper. Every change goes through `change_harpoon`, which hands
//! the list to the other columns that show it.
//!
//! The menu's key handling splits the `route.rs` / `focus.rs` way: the pure
//! [`decide_harpoon_menu_key`] maps a `Copy` snapshot + key to a
//! [`HarpoonMenuAction`], and `handle_harpoon_menu_key` only applies it. Every
//! bound (empty list, cursor at either edge, `dd` arming) is decided in the
//! pure half, so the whole key matrix is table-testable without a live menu.

use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent};

use super::state::Side;
use super::state::folder::{Seek, Want};
use super::{App, Effect, HarpoonMenu, Prompt, PromptKind};
use crate::state::Harpoon;

/// What is said of a slot that doesn't open begins with this, and by it an
/// opening is known for a slot's.
pub(super) const HARPOON: &str = "harpoon";

/// The menu state [`decide_harpoon_menu_key`] reads. `Copy` so tests construct
/// one inline.
#[derive(Debug, Clone, Copy)]
struct HarpoonMenuSnapshot {
    /// Cursor row inside the menu (0-based).
    cursor: usize,
    /// Occupied slot count.
    len: usize,
    /// A previous `d` armed the delete, so a `d` now is the confirming second.
    delete_armed: bool,
}

/// What a key does to the open harpoon menu. Each variant is a complete
/// instruction — every bound is checked in [`decide_harpoon_menu_key`], so the
/// applier never re-guards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HarpoonMenuAction {
    /// Swallow it; the menu owns all input while open.
    Ignore,
    /// `Esc` / `q`.
    Close,
    /// `j` / `k` / `g` / `G` — park the cursor here, already clamped.
    MoveTo(usize),
    /// `1`..`9` / `Enter` — jump to this 1-based slot, closing the menu.
    Jump(u8),
    /// `K` / `J` — reorder; the cursor follows the moved slot to `to`.
    Swap { from: usize, to: usize },
    /// First `d` of a `dd`.
    ArmDelete,
    /// Second `d` — drop this slot.
    DeleteAt(usize),
}

/// Decide what a key does to the harpoon menu. **Pure** (the `route.rs` /
/// `focus.rs` template), so every branch is unit-testable without a live menu.
///
/// Takes a bare [`KeyCode`]: modifiers are not consulted, matching the handler
/// this was extracted from.
const fn decide_harpoon_menu_key(snap: HarpoonMenuSnapshot, code: KeyCode) -> HarpoonMenuAction {
    let HarpoonMenuSnapshot {
        cursor,
        len,
        delete_armed,
    } = snap;
    match code {
        KeyCode::Esc | KeyCode::Char('q') => HarpoonMenuAction::Close,
        KeyCode::Char('j') | KeyCode::Down if len > 0 => {
            let last = len - 1;
            HarpoonMenuAction::MoveTo(if cursor >= last { last } else { cursor + 1 })
        }
        KeyCode::Char('k') | KeyCode::Up if len > 0 => {
            HarpoonMenuAction::MoveTo(cursor.saturating_sub(1))
        }
        KeyCode::Char('g') if len > 0 => HarpoonMenuAction::MoveTo(0),
        KeyCode::Char('G') if len > 0 => HarpoonMenuAction::MoveTo(len - 1),
        // Deliberately unguarded on `len`: a digit is direct slot addressing,
        // the same verb as `H5` outside the menu, so an empty slot closes and
        // flashes rather than doing nothing.
        KeyCode::Char(c @ '1'..='9') => HarpoonMenuAction::Jump(c as u8 - b'0'),
        KeyCode::Enter if len > 0 => HarpoonMenuAction::Jump((cursor + 1) as u8),
        KeyCode::Char('K') if cursor > 0 && len > 1 => HarpoonMenuAction::Swap {
            from: cursor,
            to: cursor - 1,
        },
        KeyCode::Char('J') if cursor + 1 < len => HarpoonMenuAction::Swap {
            from: cursor,
            to: cursor + 1,
        },
        KeyCode::Char('d') if delete_armed && cursor < len => HarpoonMenuAction::DeleteAt(cursor),
        KeyCode::Char('d') => HarpoonMenuAction::ArmDelete,
        _ => HarpoonMenuAction::Ignore,
    }
}

impl App {
    /// Path under the cursor (file or directory) that the harpoon
    /// `Ha`/`Hx` actions operate on. Returns the absolute path of
    /// the focused row, or `None` if the listing is empty.
    fn harpoon_cursor_path(&self) -> Option<PathBuf> {
        self.state
            .cur()
            .rows
            .get(self.state.cur().cursor.index)
            .map(|r| r.path.clone())
    }

    /// `Ha` — append the cursor file/dir to the project's harpoon
    /// list. Idempotent (already-harpooned paths flash and bail);
    /// hard-capped at `MAX_SLOTS`. Saves the list immediately so a
    /// crash before the next mutation doesn't lose the entry.
    pub fn harpoon_append(&mut self) {
        if self.state.cur().harpoon.is_none() {
            self.state
                .flash_error("harpoon: open a repo or set PROJECT_HOME (gP)");
            return;
        }
        let Some(path) = self.harpoon_cursor_path() else {
            self.state.flash_error("harpoon: nothing under cursor");
            return;
        };
        let label = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let Some(result) = self.change_harpoon(|h| h.append(path)) else {
            return;
        };
        match result {
            crate::state::harpoon::AppendResult::Added(slot) => {
                self.state.flash_info(format!("harpoon[{slot}] {label}"));
            }
            crate::state::harpoon::AppendResult::AlreadyPresent => {
                self.state
                    .flash_info(format!("harpoon: already in the list: {label}"));
            }
            crate::state::harpoon::AppendResult::Full => {
                self.state.flash_error(format!(
                    "harpoon is full ({} slots); Hx removes one",
                    crate::state::harpoon::MAX_SLOTS
                ));
            }
        }
    }

    /// `Hx` — remove the cursor file from the harpoon list (any
    /// slot). No-op + flash if it isn't harpooned.
    pub fn harpoon_remove(&mut self) {
        if self.state.cur().harpoon.is_none() {
            self.state
                .flash_error("harpoon: open a repo or set PROJECT_HOME (gP)");
            return;
        }
        let Some(path) = self.harpoon_cursor_path() else {
            self.state.flash_error("harpoon: nothing under cursor");
            return;
        };
        let label = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let Some(result) = self.change_harpoon(|h| h.remove(&path)) else {
            return;
        };
        match result {
            Some(slot) => {
                self.state
                    .flash_info(format!("harpoon: removed [{slot}] {label}"));
            }
            None => self
                .state
                .flash_info(format!("harpoon: not in the list: {label}")),
        }
    }

    /// `H<digit>` — jump to slot N: open the file's folder with the cursor on
    /// it, or the slot itself when it is a folder. The user picks the verb
    /// (Enter, V, ^a s) afterwards. A slot that is gone, from disk or from its
    /// archive, is said to be, and stays in the list (the user might be
    /// mid-rebase). In an archive its folder opens all the same.
    pub fn harpoon_jump(&mut self, slot: u8) -> Vec<Effect> {
        let Some(h) = self.state.cur().harpoon.as_ref() else {
            self.state
                .flash_error("harpoon: open a repo or set PROJECT_HOME (gP)");
            return Vec::new();
        };
        let Some(target) = h.get(slot).map(Path::to_path_buf) else {
            self.state.flash_info(format!("harpoon: slot {slot} empty"));
            return Vec::new();
        };
        // A slot inside an archive isn't on disk — its bytes are an index
        // entry, and the archive may not even be mounted right now. The effect
        // screen mounts what it needs.
        let in_archive = self.state.mounts.contains(&target)
            || super::archive::archive_ancestor_of(&target).is_some();
        let on_ok = Some(format!("harpoon[{slot}]"));
        if !in_archive {
            return self
                .ask_for_folder(Want {
                    on_ok,
                    ..Want::new(target, Seek::Lists, HARPOON)
                })
                .map(Effect::FileOp)
                .into_iter()
                .collect();
        }
        // A member's kind lives in the index, and only while it's mounted.
        // Unmounted, land next to it rather than guess — one keystroke from
        // either answer, and never wrong.
        let mounted = self.state.mounts.resolve(&target);
        let is_dir = mounted.is_some_and(|(mount, inner)| mount.index.is_dir(&inner));
        let (path, focus) = if is_dir {
            (target, None)
        } else if let Some(parent) = target.parent() {
            (parent.to_path_buf(), Some(target))
        } else {
            self.state
                .flash_error("harpoon: that slot has no folder above it");
            return Vec::new();
        };
        vec![Effect::ChangeDir {
            path,
            focus,
            on_ok,
            err_prefix: HARPOON,
        }]
    }

    /// What to say if `want` is a slot's and the list of its archive that `side`
    /// shows now has no such file. An archive inside another is opened by
    /// itself: until then what is in it isn't known.
    pub(super) fn slot_not_in_its_archive(&self, side: Side, want: &Want) -> Option<String> {
        let slot = want.focus.as_ref().filter(|_| want.err_prefix == HARPOON)?;
        let (mount, _) = self.state.mounts.resolve(slot)?;
        let listing = &self.state.col(side).listing;
        if listing.truncated || listing.entries.iter().any(|entry| entry.path == *slot) {
            return None;
        }
        let named = |path: &Path| {
            let name = path.file_name().unwrap_or(path.as_os_str());
            name.to_string_lossy().into_owned()
        };
        let mut above = (slot.ancestors().skip(1)).take_while(|at| *at != mount.archive());
        let unopened = above.find(|at| {
            let member = mount.member_at(at);
            member.is_some_and(|member| !mount.index.is_dir(member.inner()))
                && crate::archive::looks_mountable(&named(at))
        });
        let name = named(slot);
        Some(unopened.map_or_else(
            || format!("{HARPOON}: gone: {name}"),
            |at| {
                let archive = named(at);
                format!("{HARPOON}: {name} is in {archive}, which isn't open: open that first")
            },
        ))
    }

    /// `Hh` / `gh` — open the harpoon menu overlay. The menu
    /// intercepts subsequent keys until closed (Esc/q). No-op when
    /// the list is unset (no PROJECT_HOME).
    pub fn harpoon_open_menu(&mut self) {
        if self.state.cur().harpoon.is_none() {
            self.state
                .flash_error("harpoon: open a repo or set PROJECT_HOME (gP)");
            return;
        }
        self.refresh_harpoon();
        self.view.harpoon_menu = Some(HarpoonMenu {
            cursor: 0,
            delete_armed: false,
        });
        self.view.needs_full_repaint = true;
    }

    /// Key handler for the harpoon menu overlay. Owns all input
    /// while the menu is open. Bindings:
    ///   `j`/`k` (and arrows) — move cursor in the menu
    ///   `g`/`G` — jump to first/last slot
    ///   `1`..`9` — jump directly to slot N (and close)
    ///   `Enter` — jump to slot under cursor (and close)
    ///   `K`/`J` — swap slot up / down (reorder)
    ///   `dd` — delete slot under cursor (vim convention; first `d`
    ///          arms, second `d` confirms; any other key disarms)
    ///   `Esc`/`q` — close menu
    pub fn handle_harpoon_menu_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let Some(menu) = self.view.harpoon_menu.as_ref() else {
            return Vec::new();
        };
        let Some(h) = self.state.cur().harpoon.as_ref() else {
            self.close_harpoon_menu();
            return Vec::new();
        };
        let snap = HarpoonMenuSnapshot {
            cursor: menu.cursor,
            len: h.slots.len(),
            delete_armed: menu.delete_armed,
        };
        // Any key disarms a pending `dd`; `ArmDelete` re-arms below.
        if let Some(m) = self.view.harpoon_menu.as_mut() {
            m.delete_armed = false;
        }

        match decide_harpoon_menu_key(snap, key.code) {
            HarpoonMenuAction::Ignore => {}
            HarpoonMenuAction::Close => self.close_harpoon_menu(),
            HarpoonMenuAction::MoveTo(idx) => {
                if let Some(m) = self.view.harpoon_menu.as_mut() {
                    m.cursor = idx;
                }
            }
            HarpoonMenuAction::Jump(slot) => {
                self.close_harpoon_menu();
                return self.harpoon_jump(slot);
            }
            HarpoonMenuAction::Swap { from, to } => self.harpoon_menu_swap(from, to),
            HarpoonMenuAction::ArmDelete => {
                if let Some(m) = self.view.harpoon_menu.as_mut() {
                    m.delete_armed = true;
                }
            }
            HarpoonMenuAction::DeleteAt(idx) => self.harpoon_menu_delete(idx),
        }
        Vec::new()
    }

    /// Drop the menu overlay and force the repaint that erases it.
    const fn close_harpoon_menu(&mut self) {
        self.view.harpoon_menu = None;
        self.view.needs_full_repaint = true;
    }

    /// `K` / `J` — trade the places of the slots at `from` and `to`, its
    /// neighbour. The cursor follows the moved slot.
    fn harpoon_menu_swap(&mut self, from: usize, to: usize) {
        let (Some(moved), Some(past)) = (self.harpoon_slot_at(from), self.harpoon_slot_at(to))
        else {
            return;
        };
        self.change_harpoon(|h| {
            if to < from {
                h.put_ahead(&moved, &past);
            } else {
                h.put_ahead(&past, &moved);
            }
        });
        self.settle_harpoon_menu_cursor(Some(&moved), to);
    }

    /// `dd` — remove the slot shown at `idx`, then re-clamp the menu cursor
    /// against the shortened list so it can't dangle past the end.
    fn harpoon_menu_delete(&mut self, idx: usize) {
        let Some(path) = self.harpoon_slot_at(idx) else {
            return;
        };
        self.change_harpoon(|h| h.remove(&path));
        self.settle_harpoon_menu_cursor(None, idx);
    }

    /// The path the menu shows at 0-based `idx`. A menu change names its slots
    /// by path: a second spyc may have moved them since they were drawn.
    fn harpoon_slot_at(&self, idx: usize) -> Option<PathBuf> {
        self.state.cur().harpoon.as_ref()?.slots.get(idx).cloned()
    }

    /// Put the menu's cursor on `path` where that is still listed, else on row
    /// `idx`, clamped to the list.
    fn settle_harpoon_menu_cursor(&mut self, path: Option<&Path>, idx: usize) {
        let (at, len) = self.state.cur().harpoon.as_ref().map_or((None, 0), |h| {
            (path.and_then(|p| h.position(p)), h.slots.len())
        });
        if let Some(m) = self.view.harpoon_menu.as_mut() {
            m.cursor = at.unwrap_or_else(|| idx.min(len.saturating_sub(1)));
        }
    }

    /// `H<digit>` — [`Self::harpoon_jump`] on the list as it is saved now. The
    /// menu's own pick goes by the slots it shows.
    pub fn harpoon_jump_key(&mut self, slot: u8) -> Vec<Effect> {
        self.refresh_harpoon();
        self.harpoon_jump(slot)
    }

    /// [`Self::refresh_harpoon_for_limit`] for a prompt about to be answered.
    pub fn refresh_harpoon_for_prompt(&mut self, prompt: &Prompt) {
        if matches!(prompt.kind, PromptKind::Limit) {
            self.refresh_harpoon_for_limit(&prompt.buffer);
        }
    }

    /// `=h` and `:limit h` filter by the list as it is saved now: called with
    /// the token of a limit about to be applied.
    pub fn refresh_harpoon_for_limit(&mut self, token: &str) {
        if matches!(token.trim(), "h" | "harpoon") {
            self.refresh_harpoon();
        }
    }

    /// Take up the focused column's list as it is saved now, for every column
    /// that shows it.
    fn refresh_harpoon(&mut self) {
        if let Some(h) = self.state.cur_mut().harpoon.as_mut() {
            let before = h.slots.clone();
            h.refresh();
            if h.slots != before {
                let list = h.clone();
                self.share_harpoon(&list);
            }
        }
    }

    /// Make `edit` to the focused column's list as it is saved
    /// ([`Harpoon::change`]), and hand it on ([`Self::share_harpoon`]).
    /// `None` when it couldn't be saved, which is flashed.
    fn change_harpoon<R>(&mut self, edit: impl FnOnce(&mut Harpoon) -> R) -> Option<R> {
        let h = self.state.cur_mut().harpoon.as_mut()?;
        let result = h.change(edit);
        let list = h.clone();
        self.share_harpoon(&list);
        result
            .inspect_err(|e| {
                self.state
                    .flash_error(format!("harpoon: couldn't save: {e:#}"));
            })
            .ok()
    }

    /// Hand `list` to every column that shows its worktree's, in any open
    /// project, and rebuild their `=h` rows.
    fn share_harpoon(&mut self, list: &Harpoon) {
        for col in self.state.every_column_mut() {
            if col.harpoon.as_ref().map(|h| &h.project) == Some(&list.project) {
                col.harpoon_filter_set.clone_from(list.ancestor_set());
                col.harpoon = Some(list.clone());
            }
        }
        // A project out of view draws its rows anew when it is switched to.
        for side in self.state.active_sides() {
            let col = self.state.col(side);
            if col.temp_filter.as_deref() == Some("h")
                && col.harpoon.as_ref().map(|h| &h.project) == Some(&list.project)
            {
                self.state.rebuild_rows_keeping_cursor_for(side);
            }
        }
    }
}

#[cfg(test)]
mod menu_key_tests {
    use super::{HarpoonMenuAction, HarpoonMenuSnapshot, decide_harpoon_menu_key};
    use crossterm::event::KeyCode;

    /// A menu over `len` slots with the cursor parked at `cursor`, nothing armed.
    const fn snap(cursor: usize, len: usize) -> HarpoonMenuSnapshot {
        HarpoonMenuSnapshot {
            cursor,
            len,
            delete_armed: false,
        }
    }

    const fn armed(cursor: usize, len: usize) -> HarpoonMenuSnapshot {
        HarpoonMenuSnapshot {
            cursor,
            len,
            delete_armed: true,
        }
    }

    fn decide(s: HarpoonMenuSnapshot, c: KeyCode) -> HarpoonMenuAction {
        decide_harpoon_menu_key(s, c)
    }

    #[test]
    fn esc_and_q_close() {
        assert_eq!(decide(snap(0, 3), KeyCode::Esc), HarpoonMenuAction::Close);
        assert_eq!(
            decide(snap(0, 3), KeyCode::Char('q')),
            HarpoonMenuAction::Close
        );
    }

    #[test]
    fn j_and_k_move_and_clamp_at_both_ends() {
        assert_eq!(
            decide(snap(0, 3), KeyCode::Char('j')),
            HarpoonMenuAction::MoveTo(1)
        );
        // At the last slot `j` stays put — the menu does not wrap.
        assert_eq!(
            decide(snap(2, 3), KeyCode::Char('j')),
            HarpoonMenuAction::MoveTo(2)
        );
        assert_eq!(
            decide(snap(2, 3), KeyCode::Char('k')),
            HarpoonMenuAction::MoveTo(1)
        );
        // At the top `k` stays put.
        assert_eq!(
            decide(snap(0, 3), KeyCode::Char('k')),
            HarpoonMenuAction::MoveTo(0)
        );
    }

    #[test]
    fn arrows_mirror_j_and_k() {
        assert_eq!(
            decide(snap(0, 3), KeyCode::Down),
            decide(snap(0, 3), KeyCode::Char('j'))
        );
        assert_eq!(
            decide(snap(2, 3), KeyCode::Up),
            decide(snap(2, 3), KeyCode::Char('k'))
        );
    }

    #[test]
    fn g_and_shift_g_jump_to_the_ends() {
        assert_eq!(
            decide(snap(2, 5), KeyCode::Char('g')),
            HarpoonMenuAction::MoveTo(0)
        );
        assert_eq!(
            decide(snap(0, 5), KeyCode::Char('G')),
            HarpoonMenuAction::MoveTo(4)
        );
    }

    #[test]
    fn motions_are_inert_on_an_empty_list() {
        // Every `len`-guarded motion must fall through rather than compute a
        // cursor against `len - 1` and underflow.
        for code in [
            KeyCode::Char('j'),
            KeyCode::Char('k'),
            KeyCode::Char('g'),
            KeyCode::Char('G'),
            KeyCode::Down,
            KeyCode::Up,
            KeyCode::Enter,
        ] {
            assert_eq!(
                decide(snap(0, 0), code),
                HarpoonMenuAction::Ignore,
                "{code:?} should be inert with no slots"
            );
        }
    }

    #[test]
    fn enter_jumps_to_the_one_based_slot_under_the_cursor() {
        assert_eq!(
            decide(snap(0, 3), KeyCode::Enter),
            HarpoonMenuAction::Jump(1)
        );
        assert_eq!(
            decide(snap(2, 3), KeyCode::Enter),
            HarpoonMenuAction::Jump(3)
        );
    }

    #[test]
    fn digits_address_slots_directly_even_past_the_end() {
        // Deliberate asymmetry with the motion keys: a digit is the same verb
        // as `H5` outside the menu, so an out-of-range digit still closes the
        // menu and lets `harpoon_jump` flash "slot N empty".
        assert_eq!(
            decide(snap(0, 2), KeyCode::Char('5')),
            HarpoonMenuAction::Jump(5)
        );
        assert_eq!(
            decide(snap(0, 0), KeyCode::Char('1')),
            HarpoonMenuAction::Jump(1)
        );
        // `0` is not a slot.
        assert_eq!(
            decide(snap(0, 3), KeyCode::Char('0')),
            HarpoonMenuAction::Ignore
        );
    }

    #[test]
    fn shift_k_and_shift_j_reorder_and_carry_the_cursor() {
        assert_eq!(
            decide(snap(1, 3), KeyCode::Char('K')),
            HarpoonMenuAction::Swap { from: 1, to: 0 }
        );
        assert_eq!(
            decide(snap(1, 3), KeyCode::Char('J')),
            HarpoonMenuAction::Swap { from: 1, to: 2 }
        );
    }

    #[test]
    fn reorder_is_inert_at_the_edges() {
        // `K` at the top and `J` at the bottom have nothing to swap with.
        assert_eq!(
            decide(snap(0, 3), KeyCode::Char('K')),
            HarpoonMenuAction::Ignore
        );
        assert_eq!(
            decide(snap(2, 3), KeyCode::Char('J')),
            HarpoonMenuAction::Ignore
        );
        // A single slot can't be reordered in either direction.
        assert_eq!(
            decide(snap(0, 1), KeyCode::Char('K')),
            HarpoonMenuAction::Ignore
        );
        assert_eq!(
            decide(snap(0, 1), KeyCode::Char('J')),
            HarpoonMenuAction::Ignore
        );
    }

    #[test]
    fn first_d_arms_and_second_d_deletes() {
        assert_eq!(
            decide(snap(1, 3), KeyCode::Char('d')),
            HarpoonMenuAction::ArmDelete
        );
        assert_eq!(
            decide(armed(1, 3), KeyCode::Char('d')),
            HarpoonMenuAction::DeleteAt(1)
        );
    }

    #[test]
    fn an_armed_d_over_no_slots_re_arms_instead_of_deleting() {
        assert_eq!(
            decide(armed(0, 0), KeyCode::Char('d')),
            HarpoonMenuAction::ArmDelete
        );
    }

    #[test]
    fn unbound_keys_are_swallowed_not_leaked() {
        // The menu owns all input while open — nothing may fall through to the
        // resolver behind it.
        for code in [
            KeyCode::Char('x'),
            KeyCode::Char('z'),
            KeyCode::Tab,
            KeyCode::Left,
            KeyCode::Right,
            KeyCode::Home,
            KeyCode::F(1),
        ] {
            assert_eq!(
                decide(snap(1, 3), code),
                HarpoonMenuAction::Ignore,
                "{code:?} must be swallowed"
            );
        }
    }
}
