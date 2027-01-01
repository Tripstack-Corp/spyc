//! Off-thread live reload of the vertical-split preview (`view.right_pager`).
//!
//! When the previewed file changes on disk (detected by `is_preview_path` in
//! the fs-event ingest), the file is re-read and re-rendered. Markdown render
//! and syntect highlight scale with file size, so that work must never run on
//! the event loop (render-purity / no-blocking-IO-on-the-loop). The pure
//! builder is `pager_handler::build_pager_view_on`; this module wraps it in a
//! detached worker.
//!
//! Shape mirrors `agent_status` (and the graveyard/mermaid ops): a landing
//! (`runtime.preview.landed`), an in-flight flag (`runtime.preview.reloading`)
//! the drain clears, and a detached worker that wakes the loop with
//! `Message::Wake(Wake::PreviewReload)` on completion. The pre-recv scan drains
//! the landing via [`App::apply_preview_reloads`]. Bursts coalesce: while a reload is in flight,
//! further events set `view.preview_dirty` instead of spawning a second worker;
//! the drain re-kicks once if it's set, so the FINAL save is always the one that
//! sticks — without a thread per filesystem event.

use std::path::PathBuf;

use crate::fs::file_parts::Stamp;
use crate::ui::pager::PagerView;

use super::{App, Wake, pager_handler};

/// A reload request handed to the worker. Carries everything the pure builder
/// needs so the worker touches no `App` state: the file, a clone of the theme,
/// the side to show, and the right column's wrap width (computed on the main
/// thread, where the tty size query belongs).
pub struct PreviewReloadReq {
    pub path: PathBuf,
    pub theme: crate::ui::theme::Theme,
    /// The file's other side: its markdown rendered, its JSON laid out, its
    /// rows as a table.
    pub other_side: bool,
    pub wrap_width: u16,
    pub outline: crate::ui::pager::panel::Look,
    /// The file as the view has it, when one still like that needn't be read.
    pub known: Option<Stamp>,
}

/// Worker result, applied by [`App::apply_preview_reloads`]. Carries the source
/// path so a late result for a since-swapped/closed preview is discarded (the
/// same staleness guard `apply_landed_agent_status` uses for a switched pane).
pub enum PreviewOutcome {
    /// Rebuilt view (boxed — `PagerView` is large) for `path`.
    Reloaded { path: PathBuf, view: Box<PagerView> },
    /// The file is as the view has it.
    Unchanged,
    /// Re-read/render of `path` failed (e.g. the file was deleted); short reason.
    Failed { path: PathBuf, error: String },
}

/// Run one reload on the detached worker — all IO + the markdown/syntect render
/// happen here, off the loop.
pub fn reload(req: PreviewReloadReq) -> PreviewOutcome {
    let PreviewReloadReq {
        path,
        theme,
        other_side,
        wrap_width,
        outline,
        known,
    } = req;
    if known.is_some() {
        match pager_handler::look_again(&path) {
            Ok(now) if now == known => return PreviewOutcome::Unchanged,
            Ok(_) => {}
            Err(why) => {
                let error = format!("the file can't be read again: {why}");
                return PreviewOutcome::Failed { path, error };
            }
        }
    }
    // Reading it would bring it back, and nobody asked for that: only the file's
    // place on this Mac was given up.
    let md = std::fs::metadata(&path);
    if md.is_ok_and(|md| crate::fs::not_here::size_to_download(&path, &md).is_some()) {
        let error = "no longer on this Mac; showing the copy last read".to_owned();
        return PreviewOutcome::Failed { path, error };
    }
    match pager_handler::build_pager_view_on(&path, &theme, other_side, wrap_width, outline) {
        Ok(mut view) => {
            // The preview always rides the right column without a history entry;
            // stamp those here so the apply can install the view verbatim.
            view.mount = crate::ui::pager::Mount::RightPane;
            view.no_history = true;
            PreviewOutcome::Reloaded {
                path,
                view: Box::new(view),
            }
        }
        Err(error) => PreviewOutcome::Failed { path, error },
    }
}

impl App {
    /// Kick an off-thread reload of the right-split preview. Called from the
    /// fs-event ingest when the previewed file changed (a `&mut` settle point,
    /// never the `&self` draw pass — this spawns a thread). No-op when no
    /// preview is open. While a reload is in flight, mark `preview_dirty` and
    /// return — the in-flight worker's drain re-kicks, so a burst of saves
    /// collapses to at most one trailing re-render instead of a thread each.
    pub(crate) fn kick_preview_reload(&mut self) {
        self.reload_preview_unless(None);
    }

    /// Reload a preview that is open again if its file has changed since its
    /// text was read.
    pub(super) fn reload_preview_if_changed(&mut self) {
        let preview = self.view.project().right_pager.as_ref();
        self.reload_preview_unless(preview.and_then(|view| view.file));
    }

    fn reload_preview_unless(&mut self, known: Option<Stamp>) {
        let rendered = self.state.active_project().config.markdown.open_as_rendered;
        let preview = self.view.project().right_pager.as_ref();
        let Some((path, other_side)) = preview.and_then(|view| {
            let path = view.source_path.clone()?;
            let side = pager_handler::side_to_read_again(view, &path, rendered);
            Some((path, side))
        }) else {
            return;
        };
        if self.runtime.preview.reloading {
            self.view.preview_dirty = true;
            return;
        }
        self.runtime.preview.reloading = true;
        self.view.preview_dirty = false;
        let req = PreviewReloadReq {
            path,
            theme: self.view.theme.clone(),
            other_side,
            wrap_width: self.right_preview_body_width(),
            outline: self.outline_look(),
            known,
        };
        let results = self
            .runtime
            .preview
            .landed
            .sender(self.runtime.pane_wake_tx.clone(), Wake::PreviewReload);
        let stopped_path = req.path.clone();
        super::landing::spawn_worker(
            results,
            move || reload(req),
            move |message| PreviewOutcome::Failed {
                path: stopped_path,
                error: format!("the reload stopped: {message}"),
            },
        );
    }

    /// Pre-recv drain: install a landed off-thread reload result, preserving the
    /// current scroll position (clamped to the new length, so a shrunk file
    /// doesn't blank the viewport), the folds, the search and the look. A late
    /// result for a since-swapped/closed preview is discarded; a failed reload
    /// (deleted file, etc.) flashes in the preview's footer and KEEPS the
    /// last-good render rather than blanking it. Re-kicks once if
    /// `preview_dirty` was set while the worker ran. Returns whether a redraw is
    /// needed.
    pub(crate) fn apply_preview_reloads(&mut self) -> bool {
        let Some(outcome) = self.runtime.preview.landed.latest() else {
            return false;
        };
        self.runtime.preview.reloading = false;
        let current = self
            .view
            .project()
            .right_pager
            .as_ref()
            .and_then(|v| v.source_path.clone());
        let mut redraw = false;
        match outcome {
            PreviewOutcome::Reloaded { path, view } => {
                if current.as_deref() == Some(path.as_path()) {
                    let mut view = *view;
                    // Preserve the reader's scroll across the reload (clamped to
                    // the new last line — the file may have shrunk).
                    if let Some(old) = self.view.project_mut().right_pager.as_mut() {
                        view.go_on_from(old);
                        view.take_what_was_kept(old);
                    }
                    self.view.project_mut().right_pager = Some(view);
                    redraw = true;
                }
            }
            PreviewOutcome::Unchanged => {}
            PreviewOutcome::Failed { path, error } => {
                if current.as_deref() == Some(path.as_path())
                    && let Some(v) = self.view.project_mut().right_pager.as_mut()
                {
                    v.flash = Some(error);
                    redraw = true;
                }
            }
        }
        // A save landed while the worker ran — re-read now so the final content
        // is the one shown (the worker read a snapshot that may be stale).
        if self.view.preview_dirty {
            self.view.preview_dirty = false;
            self.kick_preview_reload();
        }
        redraw
    }
}

#[cfg(test)]
mod tests {
    use super::{App, PreviewOutcome};
    use crate::ui::pager::PagerView;
    use std::path::PathBuf;

    /// Seed `right_pager` with a preview of `path` scrolled to `scroll`.
    fn open_preview(app: &mut App, path: &str, lines: usize, scroll: usize) {
        let mut v = PagerView::new_plain(
            "doc.md".to_string(),
            (0..lines).map(|i| i.to_string()).collect(),
        );
        v.source_path = Some(PathBuf::from(path));
        v.scroll = scroll;
        app.view.project_mut().right_pager = Some(v);
    }

    fn reloaded(path: &str, lines: usize) -> PreviewOutcome {
        let mut v = PagerView::new_plain(
            "doc.md".to_string(),
            (0..lines).map(|i| format!("new {i}")).collect(),
        );
        v.source_path = Some(PathBuf::from(path));
        PreviewOutcome::Reloaded {
            path: PathBuf::from(path),
            view: Box::new(v),
        }
    }

    /// Burst-collapse: while a reload is in flight, `kick_preview_reload` marks
    /// `preview_dirty` and returns instead of spawning a SECOND worker — the
    /// design that keeps a save-storm from spawning a thread per event. (The
    /// trailing re-kick from `apply_preview_reloads` spawns a real worker, so it
    /// isn't asserted here; this pins the no-second-worker half.)
    #[test]
    fn kick_coalesces_while_a_reload_is_in_flight() {
        let mut app = App::test_app(PathBuf::from("/repo"));
        open_preview(&mut app, "/repo/doc.md", 10, 0);
        // Simulate an in-flight worker.
        app.runtime.preview.reloading = true;
        app.view.preview_dirty = false;

        app.kick_preview_reload();

        assert!(
            app.view.preview_dirty,
            "in-flight reload → mark dirty for one trailing re-render"
        );
        assert!(
            app.runtime.preview.reloading,
            "flag untouched — no second worker was kicked"
        );
    }

    /// A landed reload ends the one in flight, so the next save starts a
    /// reload instead of waiting on one that already finished.
    #[test]
    fn a_landed_reload_ends_the_one_in_flight() {
        let mut app = App::test_app(PathBuf::from("/repo"));
        open_preview(&mut app, "/repo/doc.md", 3, 0);
        app.runtime.preview.reloading = true;
        app.view.preview_dirty = false;
        app.runtime.preview.landed.land(reloaded("/repo/doc.md", 5));
        assert!(app.apply_preview_reloads());
        assert!(!app.runtime.preview.reloading);
    }

    /// A matching reload installs the fresh view and preserves the reader's
    /// scroll position (it fits within the new, longer content).
    #[test]
    fn apply_installs_and_preserves_scroll() {
        let mut app = App::test_app(PathBuf::from("/repo"));
        open_preview(&mut app, "/repo/doc.md", 3, 5);
        app.runtime
            .preview
            .landed
            .land(reloaded("/repo/doc.md", 20));

        assert!(app.apply_preview_reloads(), "a real install redraws");
        let v = app.view.project().right_pager.as_ref().unwrap();
        assert_eq!(v.lines.len(), 20, "fresh content installed");
        assert_eq!(v.scroll, 5, "reader's scroll preserved across the reload");
    }

    /// Scroll is clamped to the new last line when the file shrank, so the
    /// viewport doesn't blank past the end.
    #[test]
    fn apply_clamps_scroll_when_file_shrank() {
        let mut app = App::test_app(PathBuf::from("/repo"));
        open_preview(&mut app, "/repo/doc.md", 50, 40);
        app.runtime.preview.landed.land(reloaded("/repo/doc.md", 5));

        assert!(app.apply_preview_reloads());
        assert_eq!(
            app.view.project().right_pager.as_ref().unwrap().scroll,
            4,
            "clamped to the new last line (5 lines → index 4)"
        );
    }

    /// A late result for a since-swapped preview is discarded — the current
    /// preview is untouched and no redraw is claimed.
    #[test]
    fn apply_discards_stale_result_for_swapped_preview() {
        let mut app = App::test_app(PathBuf::from("/repo"));
        open_preview(&mut app, "/repo/current.md", 3, 0);
        app.runtime
            .preview
            .landed
            .land(reloaded("/repo/old.md", 20));

        assert!(!app.apply_preview_reloads(), "stale result → no redraw");
        let v = app.view.project().right_pager.as_ref().unwrap();
        assert_eq!(
            v.source_path.as_deref(),
            Some(PathBuf::from("/repo/current.md").as_path())
        );
        assert_eq!(v.lines.len(), 3, "current preview left intact");
    }

    /// A failed reload (e.g. the file was deleted) flashes in the preview's
    /// footer but KEEPS the last-good render rather than blanking it.
    #[test]
    fn apply_failed_keeps_last_good_and_flashes() {
        let mut app = App::test_app(PathBuf::from("/repo"));
        open_preview(&mut app, "/repo/doc.md", 7, 2);
        app.runtime.preview.landed.land(PreviewOutcome::Failed {
            path: PathBuf::from("/repo/doc.md"),
            error: "read: no such file".to_string(),
        });

        assert!(app.apply_preview_reloads());
        let v = app.view.project().right_pager.as_ref().unwrap();
        assert_eq!(v.lines.len(), 7, "last-good render kept");
        assert!(v.flash.is_some(), "error surfaced in the preview footer");
    }

    /// An app in a folder of its own.
    fn in_a_folder(test: impl FnOnce(&mut App, &std::path::Path)) {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(&tmp.path().join("state"), || {
            test(&mut App::test_app(tmp.path().to_path_buf()), tmp.path());
        });
    }

    /// The preview's file saved with `text` in it, and the reload landed.
    fn saved(app: &mut App, path: &std::path::Path, text: &str) {
        std::fs::write(path, text).unwrap();
        app.kick_preview_reload();
        app.runtime.preview.landed.wait_for_one();
        assert!(app.apply_preview_reloads());
    }

    fn preview(app: &mut App) -> &mut PagerView {
        app.view.project_mut().right_pager.as_mut().unwrap()
    }

    /// A save leaves the side of the file, its source or the formatted one,
    /// that the reader turned to with `m`.
    #[test]
    fn a_preview_stays_on_its_side_when_its_file_is_saved() {
        for (name, text, more) in [
            ("a.md", "# A\n\ntwo *words*\n", "\nmore\n"),
            ("a.json", "{\"a\":[1,2]}", "\n"),
        ] {
            for (rendered, turned) in [(true, false), (true, true), (false, false), (false, true)] {
                in_a_folder(|app, dir| {
                    let path = dir.join(name);
                    std::fs::write(&path, text).unwrap();
                    let config = &mut app.state.active_project_mut().config;
                    config.markdown.open_as_rendered = rendered;
                    app.show_preview_now(&path);
                    assert!(!turned || preview(app).toggle_markdown());
                    let side = preview(app).markdown_rendered;
                    saved(app, &path, &format!("{text}{more}"));
                    let case = format!("{name}, rendered {rendered}, turned {turned}");
                    assert_eq!(preview(app).markdown_rendered, side, "{case}");
                });
            }
        }
    }

    /// A JSON file that had no other side is laid out once a save makes it
    /// whole: no one had turned it to its text.
    #[test]
    fn a_json_preview_is_laid_out_once_it_can_be() {
        in_a_folder(|app, dir| {
            let path = dir.join("a.json");
            std::fs::write(&path, "{\"a\":[1,").unwrap();
            app.show_preview_now(&path);
            assert!(!preview(app).markdown_rendered);
            saved(app, &path, "{\"a\":[1,2]}");
            assert!(preview(app).markdown_rendered);
        });
    }

    /// Nothing landed → no redraw, no panic.
    #[test]
    fn apply_noop_when_slot_empty() {
        let mut app = App::test_app(PathBuf::from("/repo"));
        assert!(!app.apply_preview_reloads());
    }
}
