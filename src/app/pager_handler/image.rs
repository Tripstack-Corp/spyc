//! Full-screen image-overlay verbs: `handle_image_view_key` plus its save /
//! yank / theme-toggle / base64 action helpers. The overlay is modal —
//! `handle_pager_key` routes here before any pager handler when
//! `view.image_view` is `Some`. Same `impl App` child-module pattern as
//! `modes` / `motion` / `pickers`: reads App's private state via the
//! descendant-module rule (no field made `pub`); `pub(super)` for the one
//! entry the root calls.
//!
//! Every verb reads [`ImageOrigin`] to decide what it acts on, so the same key
//! does the analogous thing for a diagram and for a file (`Y` yanks a diagram's
//! source or a file's path, `o` re-renders or hands the file to the OS viewer).
//! `c` is the one origin-specific verb: only a diagram can be re-rendered in
//! another palette. A file on another host has no file here, so what would act
//! on one says why not, in the far pager's words.

use crossterm::event::{KeyCode, KeyEvent};

use crate::app::clipboard::SaidIn;
use crate::app::image_ops::ImageOrigin;
use crate::app::{App, Effect, ImageView};

/// Write the picture to a new file in `dir`: where, or why not, for the footer.
/// The name is spyc's own, whatever a host calls it.
fn save_picture(dir: std::io::Result<std::path::PathBuf>, iv: &ImageView) -> String {
    use std::io::Write as _;
    let now = crate::sysinfo::format_now().replace([' ', ':'], "_");
    let stamp = now.trim_end_matches("_UTC");
    let ext = iv.ext;
    let kind = if iv.origin.far().is_some() {
        "spyc_image"
    } else {
        "spyc_mermaid"
    };
    // `create_new` (O_EXCL): refuse an existing file rather than silently
    // clobbering it, and don't follow a symlink planted at that name — the
    // cwd is not always somewhere only the user can write.
    let result = dir.and_then(|d| {
        let p = d.join(format!("{kind}_{stamp}.{ext}"));
        std::fs::File::create_new(&p)
            .and_then(|mut f| f.write_all(&iv.encoded))
            .map(|()| p)
    });
    match result {
        Ok(p) => format!("saved: {}", p.display()),
        Err(e) => format!("save failed: {e:#}"),
    }
}

impl App {
    /// Whether the picture is of a file on another host, for which `what` isn't
    /// done: it says so.
    fn refused_for_a_far_picture(&mut self, what: &str) -> bool {
        let in_column = self.state.refused_there(what);
        let Some(iv) = self.view.image_view.as_mut() else {
            return false;
        };
        let Some(on) = iv.origin.far() else {
            return false;
        };
        iv.flash = Some(in_column.unwrap_or_else(|| {
            format!(
                "this file is on {}, where spyc only reads it: `s` saves this picture here",
                on.host
            )
        }));
        true
    }

    /// Verbs for the full-screen image overlay (modal — other keys are
    /// swallowed so nothing scrolls underneath): `s` save, `y` copy the image,
    /// `Y` copy the source/path, `c` toggle light/dark, `b` flip to a base64
    /// text buffer, `o` open externally, q/Esc/i dismiss.
    pub(crate) fn handle_image_view_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q' | 'i') => {
                self.view.image_view = None;
                self.view.needs_full_repaint = true;
            }
            KeyCode::Char('s') => self.save_image_view(),
            KeyCode::Char('Y') => self.yank_image_source(),
            KeyCode::Char('y') => self.yank_image_to_clipboard(),
            KeyCode::Char('c') => return self.toggle_image_theme(),
            KeyCode::Char('b') => self.image_to_base64_pager(),
            KeyCode::Char('o') => return self.open_image_externally(),
            _ => {}
        }
        Vec::new()
    }

    /// `s` in the image overlay: write the image to the cwd, reporting the path
    /// (or error) in the overlay footer. A small bounded write, kept inline in
    /// this overlay handler (the image overlay has no effect path of its own;
    /// the pager's text save routes through `Effect::SavePagerOutput`). A file
    /// origin is already on disk, so it reports where instead of writing a
    /// pointless duplicate.
    fn save_image_view(&mut self) {
        let refused = self.state.refused_there("save a file");
        let Some(iv) = self.view.image_view.as_mut() else {
            return;
        };
        if let ImageOrigin::File { path } = &iv.origin {
            iv.flash = Some(format!("already on disk: {}", path.display()));
            return;
        }
        let refused = refused.filter(|_| iv.origin.far().is_some());
        iv.flash = Some(refused.unwrap_or_else(|| save_picture(std::env::current_dir(), iv)));
        // Footer-only change: do NOT force a full repaint. The input arm already
        // marks a (diff) draw, which repaints the changed footer cells while
        // leaving the image cells untouched — so the inline image is not
        // re-emitted. A full repaint clears the screen and re-blits the image,
        // a visible flash on every verb keypress.
    }

    /// `Y` in the image overlay: copy what's *behind* the image — a diagram's
    /// mermaid source, or a file's path, one on another host with its host.
    fn yank_image_source(&mut self) {
        let Some((text, label)) = self.view.image_view.as_ref().map(|iv| iv.origin.yankable())
        else {
            return;
        };
        let ok = format!("{label} copied to clipboard");
        self.copy_and_say(text, ok, SaidIn::Image);
        // Footer-only — no full repaint (see `save_image_view`: avoids flashing
        // the inline image).
    }

    /// `y` in the image overlay: copy the image itself to the system clipboard
    /// (image data, via `arboard`), on a worker.
    fn yank_image_to_clipboard(&mut self) {
        let Some(iv) = &self.view.image_view else {
            return;
        };
        let encoded = std::sync::Arc::clone(&iv.encoded);
        self.copy_image_and_say(encoded, "image copied to clipboard");
        // Footer-only — no full repaint (see `save_image_view`: avoids flashing
        // the inline image).
    }

    /// `c` in the image overlay: toggle light/dark and re-render off-thread.
    /// Mermaid-only — a raster has no source to re-render from. Returns the
    /// render Effect; `apply_image_outcomes` swaps in the new protocol when it
    /// lands.
    fn toggle_image_theme(&mut self) -> Vec<Effect> {
        let Some(iv) = self.view.image_view.as_mut() else {
            return Vec::new();
        };
        let Some(source) = iv.origin.mermaid_source().map(str::to_string) else {
            iv.flash = Some("theme toggle is mermaid-only".to_string());
            self.view.needs_full_repaint = true;
            return Vec::new();
        };
        let dark = !iv.dark;
        iv.flash = Some(format!(
            "rendering {} theme\u{2026}",
            if dark { "dark" } else { "light" }
        ));
        self.view.needs_full_repaint = true;
        let (cols, rows) = self.view.term_size;
        vec![Effect::RenderMermaid(
            crate::app::mermaid_ops::MermaidRenderOp {
                source,
                mode: crate::app::mermaid_ops::MermaidMode::View {
                    cols,
                    rows: rows.saturating_sub(1),
                    dark,
                },
            },
        )]
    }

    /// `o` in the image overlay: hand the image to the OS viewer. A diagram is
    /// re-rendered at natural size by the worker first (the full-res read path);
    /// a file is already on disk, so it goes straight to the viewer — the same
    /// inline `that_detached` spawn `quick_select` uses for a URL (it forks and
    /// returns, so there is nothing to move off-thread).
    fn open_image_externally(&mut self) -> Vec<Effect> {
        if self.refused_for_a_far_picture("open a file elsewhere") {
            return Vec::new();
        }
        let Some(iv) = self.view.image_view.as_mut() else {
            return Vec::new();
        };
        match &iv.origin {
            ImageOrigin::Mermaid { source } => {
                vec![Effect::RenderMermaid(
                    crate::app::mermaid_ops::MermaidRenderOp {
                        source: source.clone(),
                        mode: crate::app::mermaid_ops::MermaidMode::Open,
                    },
                )]
            }
            ImageOrigin::File { path } => {
                iv.flash = Some(match open::that_detached(path) {
                    Ok(()) => "opened in external viewer".to_string(),
                    Err(e) => format!("open failed: {e:#}"),
                });
                Vec::new()
            }
            // Refused above.
            ImageOrigin::Far { .. } => Vec::new(),
            // Neither a transcript image nor an uncommitted paste has a file of
            // its own — spill it to a temp file first. Bounded write on the main
            // thread, like `s` above.
            ImageOrigin::Transcript { seq, .. } | ImageOrigin::Pending { seq } => {
                // Private 0700 scratch dir, never a predictable path under a
                // shared /tmp — SPYC-TRAP(viewer-temp-symlink).
                let name = format!("spyc-agent-image-{seq}.{}", iv.ext);
                iv.flash = Some(
                    match crate::app::image_ops::write_viewer_file(&name, &iv.encoded).and_then(
                        |path| {
                            open::that_detached(&path)
                                .map(|()| path.display().to_string())
                                .map_err(|e| format!("{e}"))
                        },
                    ) {
                        Ok(p) => format!("opened {p}"),
                        Err(e) => format!("open failed: {e}"),
                    },
                );
                Vec::new()
            }
        }
    }

    /// `b` in the image overlay: flip to a text pager holding the image's
    /// base64 (yank it there with the pager's own `y`). The image view is
    /// dismissed and any pager beneath pushed to history, so `q` from the
    /// base64 buffer returns where the image came from.
    fn image_to_base64_pager(&mut self) {
        use base64::Engine;
        let Some(iv) = self.view.image_view.take() else {
            return;
        };
        let b64 = base64::engine::general_purpose::STANDARD.encode(iv.encoded.as_slice());
        let lines: Vec<String> = b64
            .as_bytes()
            .chunks(120)
            .map(|c| String::from_utf8_lossy(c).into_owned())
            .collect();
        if let Some(prev) = self.view.project_mut().pager.take() {
            self.view.project_mut().pager_history.push(prev);
        }
        let title = format!("{} \u{2014} base64", iv.origin.label());
        let mut view = crate::ui::pager::PagerView::new_plain(&title, lines);
        view.far = iv.origin.far().cloned();
        self.view.project_mut().pager = Some(view);
        self.view.needs_full_repaint = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::image_ops::raster_to_protocol;
    use crate::ui::pager::OnHost;

    fn far_picture() -> ImageView {
        let picker = ratatui_image::picker::Picker::halfblocks();
        let pixels = image::DynamicImage::new_rgb8(1, 1);
        ImageView {
            protocol: raster_to_protocol(pixels, &picker, 1, 1).unwrap(),
            encoded: b"its bytes".to_vec().into(),
            ext: "png",
            dims: (1, 1),
            origin: ImageOrigin::Far {
                on: OnHost {
                    production: false,
                    host: "box".into(),
                    path: "/srv/$(reboot).sh".into(),
                },
                said: None,
            },
            dark: false,
            flash: None,
        }
    }

    /// With the list on a folder here, `s` keeps the far picture under a name
    /// of spyc's, and what needs the file itself says where that is.
    #[test]
    fn a_far_picture_is_saved_under_a_name_spyc_makes() {
        let dir = tempfile::tempdir().unwrap();
        let said = save_picture(Ok(dir.path().into()), &far_picture());
        let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().collect();
        assert_eq!(left.len(), 1, "{said}");
        let name = left[0].file_name().into_string().unwrap();
        assert!(
            name.starts_with("spyc_image_") && left[0].path().extension() == Some("png".as_ref()),
            "{name}"
        );
        assert_eq!(std::fs::read(left[0].path()).unwrap(), b"its bytes");

        let mut app = App::test_app(dir.path().into());
        app.view.image_view = Some(far_picture());
        let effects = app.handle_image_view_key(KeyEvent::from(KeyCode::Char('o')));
        assert!(effects.is_empty(), "o ran {effects:?}");
        let view = app.view.image_view.as_ref().unwrap();
        let said = view.flash.clone().unwrap_or_default();
        assert!(said.starts_with("this file is on box"), "{said}");
        let copied = ("box:/srv/$(reboot).sh".to_string(), "path");
        assert_eq!(view.origin.yankable(), copied);
    }
}
