//! Graveyard view: the `View::Graveyard` key dispatcher and its restore /
//! purge actions. Extracted verbatim from `app/mod.rs` (the impl-extraction
//! sweep), same child-module `impl App` pattern as `key_dispatch` / `render`:
//! methods read App's private state via the descendant-module rule.
//! `handle_graveyard_view_key` is `pub` (called from `key_dispatch`); the
//! restore/purge helpers stay private to this module.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::graveyard_ops::GraveyardOp;
use super::state::{ProjectId, Side};
use super::{App, Effect, Mode, Prompt, PromptKind};

/// The first `d` of a `dd`, and the entry it was typed on: a folder landing or
/// another spyc's change to the graveyard may bring another under the cursor,
/// which the second `d` doesn't purge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct HalfPurge {
    project: ProjectId,
    side: Side,
    /// Its id; none with no entry there.
    entry: Option<String>,
}

impl App {
    /// Key dispatcher for `View::Graveyard`. Bindings:
    ///   `j`/`k`/arrows       — move cursor
    ///   `g`/`G`              — first / last
    ///   `p`                  — restore the cursor entry to cwd
    ///   `P`                  — restore to original path (refuses
    ///                          to clobber existing files)
    ///   `dd` (vim-style) /   — purge cursor entry to system trash
    ///   `x`
    ///   `Z`                  — purge ALL entries to system trash
    ///                          (single-key confirm: `y` to commit)
    ///   `Esc`                — close the view, return to dir
    ///
    /// The first `d` arms `dd` for the entry it was typed on ([`HalfPurge`]),
    /// and any other key clears it.
    pub fn handle_graveyard_view_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        // Confirm-purge-all is a transient inline confirm. We
        // signal it via a one-shot Mode::Prompting; routed there
        // directly rather than reusing RemoveConfirm because the
        // semantics are distinct (we're cascading to system trash,
        // not unlinking).
        //
        // The destructive verbs (restore p/P, purge x/dd/Z) require a *bare*
        // key — matching `key.code` alone let a Ctrl-chord (`^p`, `^d`, `^x`)
        // trigger an irreversible purge/restore. A modified key falls through
        // to the `_` arm (no-op + clears the `dd` arming).
        let bare = !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        match key.code {
            KeyCode::Char('?') | KeyCode::F(1) => {
                // Reported: graveyard view had no `?` help, so the
                // restore / purge bindings were undiscoverable
                // from within the view. The pager-mounted help
                // overlay coexists fine with the underlying
                // graveyard view — Esc on the help returns to the
                // same cursor position.
                self.view.graveyard_pending_d = None;
                self.view.graveyard_pending_g = false;
                self.open_help();
            }
            KeyCode::Esc => {
                self.toggle_graveyard_view();
            }
            KeyCode::Char('j') | KeyCode::Down => {
                // Navigation clears the pending chord arming — the documented
                // contract is "any other key clears it". Without this, `d` then
                // `j` then `d` would purge the *freshly-navigated-to* entry (a
                // surprise purge), and `g` then `j` then `g` would jump to top.
                self.view.graveyard_pending_d = None;
                self.view.graveyard_pending_g = false;
                let (rpc, len) = self.cursor_extent();
                self.state.cursor_move_vertical(1, rpc, len);
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.view.graveyard_pending_d = None;
                self.view.graveyard_pending_g = false;
                let (rpc, len) = self.cursor_extent();
                self.state.cursor_move_vertical(-1, rpc, len);
            }
            KeyCode::Char('g') => {
                self.view.graveyard_pending_d = None;
                if self.view.graveyard_pending_g {
                    self.state.cur_mut().cursor.index = 0;
                    self.view.graveyard_pending_g = false;
                } else {
                    self.view.graveyard_pending_g = true;
                }
            }
            KeyCode::Char('G') => {
                self.view.graveyard_pending_d = None;
                self.view.graveyard_pending_g = false;
                let (_, len) = self.cursor_extent();
                if len > 0 {
                    self.state.cur_mut().cursor.index = len - 1;
                }
            }
            KeyCode::Char('p') if bare => {
                self.view.graveyard_pending_d = None;
                self.view.graveyard_pending_g = false;
                self.graveyard_restore(false);
            }
            KeyCode::Char('P') if bare => {
                self.view.graveyard_pending_d = None;
                self.view.graveyard_pending_g = false;
                self.graveyard_restore(true);
            }
            KeyCode::Char('x') if bare => {
                self.view.graveyard_pending_d = None;
                self.view.graveyard_pending_g = false;
                return self.graveyard_purge_cursor_entry();
            }
            KeyCode::Char('d') if bare => {
                self.view.graveyard_pending_g = false;
                let half = self.half_purge();
                if self.view.graveyard_pending_d.take().as_ref() == Some(&half) {
                    return self.graveyard_purge_cursor_entry();
                }
                self.view.graveyard_pending_d = Some(half);
            }
            KeyCode::Char('Z') if bare => {
                self.view.graveyard_pending_d = None;
                self.view.graveyard_pending_g = false;
                self.state.mode = Mode::Prompting(Prompt::simple(
                    PromptKind::GraveyardPurgeAllConfirm(self.state.graveyard.clone()),
                    "purge ALL graveyard entries to system trash? (y/N): ",
                ));
            }
            _ => {
                self.view.graveyard_pending_d = None;
                self.view.graveyard_pending_g = false;
            }
        }
        Vec::new()
    }

    /// Open the graveyard view, or close it. A half-typed `dd` or `gg` ends
    /// with the view it was typed in.
    pub(super) fn toggle_graveyard_view(&mut self) {
        self.view.graveyard_pending_d = None;
        self.view.graveyard_pending_g = false;
        self.state.open_graveyard_view();
    }

    /// The first `d` of a `dd` typed now.
    fn half_purge(&self) -> HalfPurge {
        HalfPurge {
            project: self.state.active,
            side: self.state.focused_side(),
            entry: self.graveyard_cursor_entry().map(|entry| entry.id),
        }
    }

    /// The focused column's rows-per-grid-column and row count: the graveyard
    /// view lives in whichever column opened it.
    fn cursor_extent(&self) -> (usize, usize) {
        let c = self.state.cur();
        (c.grid_dims.rows_per_col as usize, c.rows.len())
    }

    /// The entry the focused column shows under its cursor, by the row's id: a
    /// restore or purge in the other column changes the graveyard under these
    /// rows, so a row number may name another entry.
    fn graveyard_cursor_entry(&self) -> Option<crate::state::graveyard::Entry> {
        let col = self.state.cur();
        let id = col.rows.get(col.cursor.index)?.entry_id.as_ref()?;
        self.state.graveyard.iter().find(|e| &e.id == id).cloned()
    }

    /// Restore the cursor entry from the graveyard. `to_original`
    /// = true means the original path (use `Graveyard::restore`
    /// with the orig dir as dest); false = current cwd.
    fn graveyard_restore(&mut self, to_original: bool) {
        let Some(entry) = self.graveyard_cursor_entry() else {
            self.state.flash_error("graveyard: no entry under cursor");
            return;
        };
        let dest = if to_original {
            entry.orig_path.parent().map_or_else(
                || std::path::PathBuf::from("/"),
                std::path::Path::to_path_buf,
            )
        } else {
            self.state.cur().listing.dir.clone()
        };
        match crate::state::graveyard::Graveyard::restore(&entry, &dest) {
            Ok(()) => {
                // Restoration succeeded — drop the entry from the
                // graveyard so the user doesn't think it's still there.
                crate::state::graveyard::Graveyard::delete_entry(&entry);
                let where_ = if to_original { "original" } else { "cwd" };
                self.state
                    .flash_info(format!("restored {} ({where_})", entry.filename));
                self.state.refresh_listing(); // dest may be cwd
                self.reload_graveyard_rows();
            }
            Err(e) => {
                self.state
                    .flash_error(format!("restore failed: {e:#} (target may already exist)"));
            }
        }
    }

    /// Purge the cursor entry to system trash, on a worker. Used by `dd` and
    /// `x`. Its row stays until the trash has it.
    fn graveyard_purge_cursor_entry(&mut self) -> Vec<Effect> {
        let Some(entry) = self.graveyard_cursor_entry() else {
            self.state.flash_error("graveyard: no entry under cursor");
            return Vec::new();
        };
        self.state
            .flash_info(format!("moving {} to the system trash…", entry.filename));
        let entry = Box::new(entry);
        vec![Effect::Graveyard(GraveyardOp::Purge { entry })]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::graveyard_ops::GraveyardOutcome;
    use crate::state::graveyard::{Graveyard, Purge};

    /// The trash may take as long as it likes, a Finder that hangs for ever.
    #[test]
    fn dd_and_x_leave_the_purge_to_a_worker() {
        for keys in ["dd", "x"] {
            let root = tempfile::tempdir().unwrap();
            crate::state::with_state_root(&root.path().join("state"), || {
                let file = root.path().join("a.txt");
                std::fs::write(&file, "alpha").unwrap();
                Graveyard::write_entry(&file).unwrap();
                let mut app = App::test_app(root.path().to_path_buf());
                app.toggle_graveyard_view();
                let mut effects = Vec::new();
                for c in keys.chars() {
                    effects.extend(app.handle_graveyard_view_key(bare(c)));
                }
                assert!(
                    matches!(effects[..], [Effect::Graveyard(_)]),
                    "{keys}: {effects:?}, {:?}",
                    app.flash_text()
                );
                assert_eq!(Graveyard::load().entries.len(), 1, "{keys}");
            });
        }
    }

    /// The row goes when the entry has gone, and a purge that finds it on its way or gone
    /// is no error.
    #[test]
    fn what_a_purge_came_to_is_said_and_its_row_goes_with_the_entry() {
        let root = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&root.path().join("state"), || {
            let file = root.path().join("a.txt");
            std::fs::write(&file, "alpha").unwrap();
            let entry = Graveyard::write_entry(&file).unwrap();
            let mut app = App::test_app(root.path().to_path_buf());
            app.toggle_graveyard_view();
            let mut landed = |result: Result<Purge, String>| {
                app.file_graveyard_outcome(GraveyardOutcome::PurgedOne {
                    filename: "a.txt".into(),
                    result,
                });
                app.apply_graveyard_outcomes();
                let said = app.flash_text().unwrap().to_owned();
                (said, app.state.cur().rows.len())
            };
            let (said, rows) = landed(Ok(Purge::Underway));
            assert_eq!(said, "a.txt is on its way to the system trash already");
            assert_eq!(rows, 1);
            Graveyard::delete_entry(&entry);
            let (said, rows) = landed(Ok(Purge::Moved));
            assert_eq!(said, "→ system trash: a.txt");
            assert_eq!(rows, 0);
            let (said, _) = landed(Ok(Purge::Gone));
            assert_eq!(said, "a.txt has left the graveyard already");
            // Last, as nothing else is shown until an error has been drawn.
            let (said, _) = landed(Err("trash: no".into()));
            assert_eq!(said, "purge failed: trash: no");
        });
    }

    fn bare(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    /// Regression: `d` arms a single-key purge; navigating with `j`/`k` must
    /// clear that arming so a subsequent stray `d` can't purge whatever entry
    /// the cursor landed on. (Documented contract: "any other key clears it".)
    #[test]
    fn navigation_clears_dd_arming() {
        let mut app = App::test_app(std::env::temp_dir());
        app.seed_rows(&["a", "b", "c"]);

        app.handle_graveyard_view_key(bare('d'));
        assert!(
            app.view.graveyard_pending_d.is_some(),
            "first `d` should arm the purge"
        );
        app.handle_graveyard_view_key(bare('j'));
        assert!(
            app.view.graveyard_pending_d.is_none(),
            "`j` must clear the `dd` arming (else `d j d` is a surprise purge)"
        );

        app.handle_graveyard_view_key(bare('d'));
        app.handle_graveyard_view_key(bare('k'));
        assert!(
            app.view.graveyard_pending_d.is_none(),
            "`k` must clear the `dd` arming"
        );
    }

    /// Same contract for the `gg` chord: navigating between the two `g`s must
    /// cancel the pending jump-to-top.
    #[test]
    fn navigation_clears_gg_arming() {
        let mut app = App::test_app(std::env::temp_dir());
        app.seed_rows(&["a", "b", "c"]);

        app.handle_graveyard_view_key(bare('g'));
        assert!(app.view.graveyard_pending_g, "first `g` should arm `gg`");
        app.handle_graveyard_view_key(bare('j'));
        assert!(
            !app.view.graveyard_pending_g,
            "`j` must clear the `gg` arming"
        );
    }
}
