//! The image-display path: encoded bytes → a `ratatui_image::Protocol` sized to
//! the terminal → the full-screen [`ImageView`](crate::app::ImageView) overlay.
//!
//! One channel serves every producer of a displayable image. A mermaid diagram
//! ([`mermaid_ops`](crate::app::mermaid_ops)) rasterizes its SVG first and an
//! image file is read off disk here, but both land as an [`ImageOutcome`] on
//! `runtime.image_results` and wake the loop with `Message::Wake(Wake::Image)`;
//! [`App::apply_image_outcomes`] installs whichever arrives. What the overlay's
//! verbs do with the result is driven by [`ImageOrigin`], not by which producer
//! ran.
//!
//! Decode and protocol encode are both far too heavy for the loop (a 4K raster
//! is ~33 MB of RGBA), so every path here runs on a detached worker — the
//! `graveyard_ops` shape: Effect → worker → Runtime slot → payloadless Message
//! → pre-recv drain.

use std::path::PathBuf;

use ratatui_image::Resize;
use ratatui_image::picker::Picker;
use ratatui_image::protocol::Protocol;

use crate::app::state::ProjectId;
use crate::ui::pager::OnHost;

/// Encoded image limit, shared by file and transcript reads.
pub const MAX_IMAGE_BYTES: u64 = crate::state::transcript_images::MAX_IMAGE_BYTES;

/// A decoded image ready for the overlay: the blittable protocol, the extension
/// matching the bytes it came from, and the natural pixel size.
pub type BuiltImage = (Protocol, &'static str, (u32, u32));

/// Where the image on screen came from — the discriminator the overlay verbs
/// read. Every verb means something for every origin (there are no dead keys),
/// if only why not, for one on another host:
/// `Y` copies a diagram's source or a file's path, `o` re-renders a diagram or
/// hands the file to the OS viewer, `c` (theme) is the one diagram-only verb
/// because only a diagram can be re-rendered in another palette.
#[derive(Debug, Clone)]
pub enum ImageOrigin {
    /// A ```mermaid block rendered by `mermaid_ops`; carries its source so the
    /// diagram can be re-rendered (`c`) or yanked (`Y`).
    Mermaid { source: String },
    /// An image file opened from the list.
    File { path: PathBuf },
    /// An image pasted into a pane but not yet sent — spyc's clipboard capture.
    Pending { seq: usize },
    /// An image the agent received, read back out of its transcript. Carries
    /// what the gallery row showed so the overlay can still identify it once
    /// the list is gone.
    Transcript {
        /// spyc's own sequence number, e.g. `3`.
        seq: usize,
        /// The agent's own `[Image #N]` label, when the prompt carried one.
        agent_label: Option<String>,
        /// The prompt this image arrived with — what `Y` yanks.
        prompt: String,
    },
    /// A file on another host, whose bytes alone are here, with what is `said`
    /// of it as it opens.
    Far { on: OnHost, said: Option<String> },
}

impl ImageOrigin {
    /// The mermaid source, when this is a diagram — the gate for the verbs that
    /// only a re-renderable diagram supports.
    pub fn mermaid_source(&self) -> Option<&str> {
        match self {
            Self::Mermaid { source } => Some(source),
            Self::File { .. }
            | Self::Transcript { .. }
            | Self::Pending { .. }
            | Self::Far { .. } => None,
        }
    }

    /// Short label for the overlay footer.
    pub fn label(&self) -> String {
        match self {
            Self::Mermaid { .. } => "mermaid diagram".to_string(),
            Self::File { path } => path.file_name().map_or_else(
                || path.display().to_string(),
                |n| n.to_string_lossy().into(),
            ),
            // The agent's own label is what the user saw in its output, so lead
            // with it and keep spyc's sequence as the disambiguator — the agent's
            // counter restarts, so it can't stand alone.
            Self::Transcript {
                seq, agent_label, ..
            } => match agent_label {
                Some(l) => format!("image {seq} (agent {l})"),
                None => format!("image {seq}"),
            },
            Self::Pending { seq } => format!("pasted image {seq} (not sent yet)"),
            Self::Far { on, .. } => format!("{}:{}", on.host, on.path.display()),
        }
    }

    /// The file on another host that it is.
    pub const fn far(&self) -> Option<&OnHost> {
        match self {
            Self::Far { on, .. } => Some(on),
            _ => None,
        }
    }

    /// Why its picture isn't shown, `why` being the decoder's word for it.
    fn not_shown(&self, why: &str) -> String {
        let label = self.label();
        if self.far().is_none() {
            return format!("{label}: {why}");
        }
        format!("{label} isn't shown: it is cut short, broken or too large a picture ({why})")
    }

    /// What `Y` copies for this origin, with a word for the flash.
    pub fn yankable(&self) -> (String, &'static str) {
        match self {
            Self::Mermaid { source } => (source.clone(), "mermaid source"),
            Self::File { path } => (path.display().to_string(), "path"),
            Self::Transcript { prompt, .. } => (prompt.clone(), "prompt"),
            // Nothing textual behind it yet — the prompt is still being typed.
            // And a path on another host isn't one to use here.
            Self::Pending { .. } | Self::Far { .. } => (String::new(), "nothing"),
        }
    }
}

/// Open an image file full-screen: read + decode + build a `Protocol` for a
/// `cols`×`rows` cell box, all on the worker.
#[derive(Debug)]
pub struct ImageOpenOp {
    pub path: PathBuf,
    pub cols: u16,
    pub rows: u16,
}

/// Index an agent transcript's images (the `^a g` gallery). A multi-MB file of
/// base64 — never on the loop.
#[derive(Debug, Clone)]
pub struct TranscriptIndexOp {
    pub request_id: u64,
    pub tab_id: String,
    pub agent_name: &'static str,
    pub spec: crate::agent::TranscriptImageSpec,
    pub query: Box<TranscriptImageQuery>,
}

/// Owned pane snapshot: the worker resolves the same session even if the pane
/// changes before it runs. No filesystem lookup occurs while planning it.
#[derive(Debug, Clone)]
pub struct TranscriptImageQuery {
    pub cwd: PathBuf,
    pub spawn_epoch_secs: u64,
    pub command: String,
    pub session_id: Option<String>,
    pub codex_home: Option<PathBuf>,
    /// Resolved on the worker, which may read the pane's launch record.
    pub claude_home: crate::agent::claude_home::Lookup,
}

impl TranscriptImageQuery {
    pub(super) fn borrowed<'a>(
        &'a self,
        claude_home: Option<&'a std::path::Path>,
    ) -> crate::agent::TranscriptQuery<'a> {
        crate::agent::TranscriptQuery {
            cwd: &self.cwd,
            spawn_epoch_secs: self.spawn_epoch_secs,
            command: &self.command,
            session_id: self.session_id.as_deref(),
            codex_home: self.codex_home.as_deref(),
            claude_home,
        }
    }
}

pub struct TranscriptIndexResult {
    pub request_id: u64,
    pub tab_id: String,
    pub path: Result<PathBuf, String>,
    pub images: Vec<crate::state::transcript_images::TranscriptImage>,
}

/// Show already-in-hand bytes full-screen: no fetch, just decode + protocol.
#[derive(Debug)]
pub struct ImageBytesOp {
    pub bytes: Vec<u8>,
    pub origin: ImageOrigin,
    pub cols: u16,
    pub rows: u16,
}

/// Grab whatever image is on the system clipboard right now, for the tab the
/// user is pasting into.
#[derive(Debug)]
pub struct ClipboardCaptureOp {
    pub tab_id: String,
    pub epoch: u64,
    /// [`PendingImage::paste`](super::state::PendingImage::paste).
    pub paste: u64,
    /// [`PendingImage::others`](super::state::PendingImage::others).
    pub others: Option<std::collections::BTreeSet<u32>>,
}

/// Open one already-indexed transcript image: re-read its record, decode the
/// base64, build the protocol.
#[derive(Debug)]
pub struct TranscriptImageOpenOp {
    pub path: PathBuf,
    pub entry: crate::state::transcript_images::TranscriptImage,
    pub cols: u16,
    pub rows: u16,
}

/// Worker result, applied by [`App::apply_image_outcomes`].
pub enum ImageOutcome {
    /// Ready to blit: the protocol plus the *encoded* bytes (kept for `s`/`y`/`b`
    /// without a re-render) and the natural pixel dimensions for the footer.
    Viewed {
        protocol: Box<Protocol>,
        encoded: Vec<u8>,
        /// Extension for `s`, from the decoded format — NOT from the source
        /// filename, which may lie or be absent.
        ext: &'static str,
        dims: (u32, u32),
        origin: ImageOrigin,
        /// Whether this render used the dark theme — mermaid's `c` toggle reads it.
        dark: bool,
    },
    /// A transcript's image index, ready for the gallery. Empty is a legitimate
    /// result (no images in this conversation), so the drain says so rather
    /// than opening an empty list.
    Indexed(TranscriptIndexResult),
    /// A clipboard image grabbed as the user pasted it into a pane.
    Captured {
        tab_id: String,
        epoch: u64,
        paste: u64,
        others: Option<std::collections::BTreeSet<u32>>,
        encoded: Vec<u8>,
        dims: (u32, u32),
    },
    /// The paste carried no image. The overwhelmingly common outcome of a
    /// capture — a distinct variant so the drain can stay completely silent
    /// (and skip the redraw) rather than flashing a non-event on every paste.
    NothingCaptured { tab_id: String, paste: u64 },
    /// The small preview of an unsent image (`paste_preview`).
    Previewed(super::paste_preview::BuiltPreview),
    /// Handed to the OS viewer (mermaid's `o`); nothing to install.
    Opened,
    /// The image open full-screen, `encoded`, built again for its terminal
    /// ([`App::rebuild_open_image`]); `None` when it couldn't be.
    Rebuilt {
        encoded: std::sync::Arc<Vec<u8>>,
        protocol: Option<Box<Protocol>>,
    },
    /// Complete, user-facing failure reason — flashed verbatim, so the producer
    /// (not the drain) owns the wording.
    Failed(String),
}

/// Read `op.path` and build its protocol. Runs on the detached worker.
pub fn open_image_file(op: ImageOpenOp, picker: Option<Picker>) -> ImageOutcome {
    let ImageOpenOp { path, cols, rows } = op;
    let Some(picker) = picker else {
        return ImageOutcome::Failed(no_protocol_reason(Some(FILE_ELSEWHERE)));
    };
    match std::fs::metadata(&path) {
        Ok(md) if md.len() > MAX_IMAGE_BYTES => {
            return ImageOutcome::Failed(format!(
                "{}: too large to decode ({} MB)",
                path.display(),
                md.len() / (1024 * 1024)
            ));
        }
        Ok(_) => {}
        Err(e) => return ImageOutcome::Failed(format!("{}: {e}", path.display())),
    }
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) => return ImageOutcome::Failed(format!("{}: {e}", path.display())),
    };
    match build_view(&bytes, &picker, cols, rows) {
        Ok((protocol, ext, dims)) => ImageOutcome::Viewed {
            protocol: Box::new(protocol),
            encoded: bytes,
            ext,
            dims,
            origin: ImageOrigin::File { path },
            dark: false,
        },
        Err(e) => ImageOutcome::Failed(format!("{}: {e}", path.display())),
    }
}

/// Build the overlay for bytes the caller already holds. Runs on the detached
/// worker — decode plus protocol encode is the same cost wherever the bytes
/// came from.
pub fn show_image_bytes(op: ImageBytesOp, picker: Option<Picker>) -> ImageOutcome {
    let ImageBytesOp {
        bytes,
        origin,
        cols,
        rows,
    } = op;
    let Some(picker) = picker else {
        return ImageOutcome::Failed(no_protocol_reason(None));
    };
    // A decoder makes up what a file on its way from a host has lost.
    if origin.far().is_some() && !crate::fs::picture::is_whole(&bytes) {
        return ImageOutcome::Failed(origin.not_shown("it ends before its picture does"));
    }
    match build_view(&bytes, &picker, cols, rows) {
        Ok((protocol, ext, dims)) => ImageOutcome::Viewed {
            protocol: Box::new(protocol),
            encoded: bytes,
            ext,
            dims,
            origin,
            dark: false,
        },
        Err(e) => ImageOutcome::Failed(origin.not_shown(&e)),
    }
}

/// Read the clipboard image, if there is one. Runs on the detached worker —
/// see `clipboard::read_image` for why it must.
pub fn capture_clipboard_image(op: ClipboardCaptureOp) -> ImageOutcome {
    match crate::clipboard::read_image() {
        Ok(Some((encoded, dims))) => ImageOutcome::Captured {
            tab_id: op.tab_id,
            epoch: op.epoch,
            paste: op.paste,
            others: op.others,
            encoded,
            dims,
        },
        // Nothing there, or the read itself failed — both are the same
        // non-event to the user, who pressed paste, not "spyc, read my
        // clipboard". Neither is worth a flash.
        Ok(None) | Err(_) => ImageOutcome::NothingCaptured {
            tab_id: op.tab_id,
            paste: op.paste,
        },
    }
}

/// Index a transcript's images. Runs on the detached worker.
pub fn index_transcript(op: TranscriptIndexOp) -> ImageOutcome {
    let claude_home = op.query.claude_home.resolve();
    let path = (op.spec.resolve)(op.query.borrowed(claude_home.as_deref()))
        .ok_or_else(|| format!("{}: no transcript found for this session", op.agent_name));
    let images = path.as_ref().map_or_else(
        |_| Vec::new(),
        |path| match op.spec.format {
            crate::state::transcript_images::Format::Claude => {
                crate::state::transcript_images::index(path)
            }
            crate::state::transcript_images::Format::Codex => {
                crate::state::codex_images::index(path)
            }
            crate::state::transcript_images::Format::Agy => {
                crate::state::agy_transcript::index_images(path)
            }
        },
    );
    ImageOutcome::Indexed(TranscriptIndexResult {
        request_id: op.request_id,
        tab_id: op.tab_id,
        path,
        images,
    })
}

/// Re-read one indexed transcript image and build its protocol. Runs on the
/// detached worker.
pub fn open_transcript_image(op: TranscriptImageOpenOp, picker: Option<Picker>) -> ImageOutcome {
    let TranscriptImageOpenOp {
        path,
        entry,
        cols,
        rows,
    } = op;
    let Some(picker) = picker else {
        return ImageOutcome::Failed(no_protocol_reason(None));
    };
    let bytes = match crate::state::transcript_images::load(&path, &entry) {
        Ok(b) => b,
        Err(e) => return ImageOutcome::Failed(format!("image {}: {e}", entry.seq)),
    };
    match build_view(&bytes, &picker, cols, rows) {
        Ok((protocol, ext, dims)) => ImageOutcome::Viewed {
            protocol: Box::new(protocol),
            encoded: bytes,
            ext,
            dims,
            origin: ImageOrigin::Transcript {
                seq: entry.seq,
                agent_label: entry.agent_label,
                prompt: entry.prompt_excerpt,
            },
            dark: false,
        },
        Err(e) => ImageOutcome::Failed(format!("image {}: {e}", entry.seq)),
    }
}

/// Encoded bytes → a `Protocol` fitted to a `cols`×`rows` cell box, plus the
/// format's extension and the natural pixel size.
///
/// `Resize::Fit` only ever *downscales*, so a small raster keeps its natural
/// size rather than being blown up to fill the screen — right for a photo
/// (upscaling only adds blur), and why mermaid rasterizes its vector source at
/// the box size beforehand instead of relying on this.
pub fn build_view(
    bytes: &[u8],
    picker: &Picker,
    cols: u16,
    rows: u16,
) -> Result<BuiltImage, String> {
    if bytes.len() as u64 > MAX_IMAGE_BYTES {
        return Err("image exceeds the 64 MiB limit".into());
    }
    let (img, format) = crate::fs::picture::decode(bytes)?;
    let dims = (
        image::GenericImageView::width(&img),
        image::GenericImageView::height(&img),
    );
    let protocol = raster_to_protocol(img, picker, cols, rows)?;
    Ok((protocol, ext_for(format), dims))
}

/// The shared last mile: a decoded raster → a `Protocol` for a `cols`×`rows`
/// cell box. Every producer funnels through here so sizing can't drift between
/// the mermaid path and the file path.
pub fn raster_to_protocol(
    img: image::DynamicImage,
    picker: &Picker,
    cols: u16,
    rows: u16,
) -> Result<Protocol, String> {
    let box_size = ratatui::layout::Size::new(cols, rows);
    let in_tmux = crate::terminal::named::images_in_tmux();
    if in_tmux == picker.tmux_detected() {
        picker.new_protocol(img, box_size, Resize::Fit(None))
    } else {
        protocol_through(in_tmux, &img, picker, box_size)
    }
    .map_err(|e| format!("protocol: {e}"))
}

/// `Picker::new_protocol` for a terminal that is tmux (`in_tmux`) or isn't
/// where spyc started in the other: a `Picker` wraps what it makes for tmux
/// by spyc's own environment, and can't be told otherwise (#1864).
fn protocol_through(
    in_tmux: bool,
    img: &image::DynamicImage,
    picker: &Picker,
    box_size: ratatui::layout::Size,
) -> Result<Protocol, ratatui_image::errors::Errors> {
    use ratatui_image::picker::ProtocolType;
    use ratatui_image::protocol::{
        halfblocks::Halfblocks, iterm2::Iterm2, kitty::Kitty, sixel::Sixel,
    };
    use std::hash::{BuildHasher as _, RandomState};
    let fit = Resize::Fit(None);
    let size = fit.size_for(img, picker.font_size(), box_size);
    let img = fit.resize(img, picker.font_size(), size, None);
    Ok(match picker.protocol_type() {
        ProtocolType::Halfblocks => Protocol::Halfblocks(Halfblocks::new(img, size)?),
        ProtocolType::Sixel => Protocol::Sixel(Sixel::new(img, size, in_tmux)?),
        ProtocolType::Iterm2 => Protocol::ITerm2(Iterm2::new(img, size, in_tmux)?),
        ProtocolType::Kitty => {
            // An id of its own, as `Picker` gives each image.
            let id = RandomState::new().hash_one(std::process::id()) as u32;
            Protocol::Kitty(Kitty::new(img, size, id, in_tmux, false, false)?)
        }
    })
}

/// Path for a file spyc hands to the OS image viewer, inside a private
/// per-process scratch directory.
///
/// SPYC-TRAP(viewer-temp-symlink): never build this path by joining
/// `env::temp_dir()` directly. `fs::write` follows symlinks, so a *predictable*
/// name under a shared `/tmp` (Linux's default; macOS's `$TMPDIR` is per-user
/// and mode 700) lets any local user pre-create that name as a symlink and turn
/// the user's keypress into an arbitrary-file overwrite. The scratch dir is
/// created by `tempfile` with a random name, `O_EXCL` and mode 0700, so there
/// is nothing to pre-plant and nothing else can read the images either.
///
/// The directory is created once and deliberately outlives the process (the
/// external viewer needs the file after spyc has moved on), which is why
/// `name` can stay stable per content — re-opening the same diagram reuses its
/// file instead of littering.
pub fn viewer_scratch_path(name: &str) -> Result<PathBuf, String> {
    static DIR: std::sync::OnceLock<Result<PathBuf, String>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        // `0700` whatever the umask: the images (often the user's screenshots)
        // aren't readable by other local users while they sit here.
        crate::state::private::temp_dir("spyc-view-")
            .map(tempfile::TempDir::keep)
            .map_err(|e| format!("create scratch dir: {e:#}"))
    })
    .as_ref()
    .map(|dir| dir.join(name))
    .map_err(Clone::clone)
}

/// Write `bytes` to the viewer's scratch file `name` ([`viewer_scratch_path`])
/// and say where it is.
pub fn write_viewer_file(name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    let path = viewer_scratch_path(name)?;
    crate::state::private::write(&path, bytes)
        .map_err(|e| format!("write {}: {e:#}", path.display()))?;
    Ok(path)
}

/// Why nothing can be shown inline, with the way out where there is one.
/// Shared so every path gives the same answer to the same terminal limitation.
pub fn no_protocol_reason(way_out: Option<&str>) -> String {
    let reason = "terminal has no image protocol";
    way_out.map_or_else(|| reason.to_string(), |way| format!("{reason} ({way})"))
}

/// The way out for a file: `o` in the list is a mask's key, and no other opens
/// a picture elsewhere.
const FILE_ELSEWHERE: &str = if cfg!(target_os = "macos") {
    "`;open %` opens it elsewhere"
} else {
    "`;xdg-open %` opens it elsewhere"
};

/// Extension for the `s` (save) verb, from the *decoded* format.
const fn ext_for(format: image::ImageFormat) -> &'static str {
    match format {
        image::ImageFormat::Jpeg => "jpg",
        image::ImageFormat::Gif => "gif",
        image::ImageFormat::WebP => "webp",
        _ => "png",
    }
}

impl super::App {
    /// Run `work` on a detached image worker, land its outcome on
    /// `runtime.image_results`, and wake the loop. `work` is handed the
    /// graphics-protocol picker (detected once at startup; `None` ⇒ no
    /// protocol) so it can build a `Protocol` off-thread. The single spawn
    /// site, so every outcome is tagged with the project active at the spawn:
    /// the one whose handler asked (`run_effects` runs in the user's project).
    pub(super) fn spawn_image_work(
        &self,
        work: impl FnOnce(Option<Picker>) -> ImageOutcome + Send + 'static,
    ) {
        self.spawn_image_work_or(work, |why| ImageOutcome::Failed(format!("image: {why}")));
    }

    /// [`Self::spawn_image_work`], with `failed` as what lands if `work`
    /// panics or gets no thread.
    pub(super) fn spawn_image_work_or(
        &self,
        work: impl FnOnce(Option<Picker>) -> ImageOutcome + Send + 'static,
        failed: impl FnOnce(String) -> ImageOutcome + Send + 'static,
    ) {
        let origin = self.state.active;
        let results = self
            .runtime
            .image_results
            .sender(self.runtime.pane_wake_tx.clone(), super::Wake::Image);
        let picker = self.runtime.picker.clone();
        let cooking = self.start_cooking();
        super::landing::spawn_worker(
            results,
            move || {
                let _cooking = cooking;
                (origin, work(picker))
            },
            move |why| (origin, failed(why)),
        );
    }

    /// Build the image open full-screen again, for a terminal that has now said
    /// which protocol it speaks (#2212).
    pub(super) fn rebuild_open_image(&self) {
        let Some(view) = &self.view.image_view else {
            return;
        };
        let bytes = view.encoded.clone();
        let (cols, rows) = self.view.term_size;
        self.spawn_image_work_or(
            move |picker| {
                let built = picker.and_then(|picker| {
                    build_view(&bytes, &picker, cols, rows.saturating_sub(1)).ok()
                });
                ImageOutcome::Rebuilt {
                    encoded: bytes,
                    protocol: built.map(|(protocol, ..)| Box::new(protocol)),
                }
            },
            |_| ImageOutcome::Rebuilt {
                encoded: std::sync::Arc::default(),
                protocol: None,
            },
        );
    }

    /// Pre-recv drain: install finished image renders and flash failures.
    /// Returns whether a redraw is needed. Mirrors `apply_graveyard_outcomes`.
    pub(crate) fn apply_image_outcomes(&mut self) -> bool {
        let landed = self.runtime.image_results.drain();
        if landed.is_empty() {
            return false;
        }
        let mut redraw = false;
        for (origin, outcome) in landed {
            // Per-outcome, not blanket: an empty clipboard capture must not
            // force a frame (see `NothingCaptured`), and it can share a batch
            // with outcomes that do.
            redraw |= !matches!(outcome, ImageOutcome::NothingCaptured { .. });
            if origin == self.state.active {
                self.apply_one_image_outcome(outcome);
            } else {
                self.apply_image_outcome_elsewhere(origin, outcome);
            }
        }
        redraw
    }

    /// An outcome for a project the user isn't in ([`App::land_in`]). The
    /// overlay covers the screen and its verbs act on the project in view, so
    /// an image is not shown, and the user is told. A capture is kept for its
    /// tab, and an index reaches the gallery that asked for it, if that is
    /// still open. A message reaches the user named for the project, never
    /// that project's pager, which they can't see.
    fn apply_image_outcome_elsewhere(&mut self, origin: ProjectId, outcome: ImageOutcome) {
        match outcome {
            ImageOutcome::Viewed { .. } => {
                self.drop_landing(origin, "image not shown; open it again there");
            }
            ImageOutcome::Indexed(result) => {
                self.land_in(origin, |app| app.apply_gallery_index(result));
            }
            ImageOutcome::Captured {
                tab_id,
                epoch,
                paste,
                others,
                encoded,
                dims,
            } => {
                self.land_in(origin, |app| {
                    app.note_paste_read(&tab_id, paste);
                    app.stash_pending_image(tab_id, epoch, paste, others, encoded, dims);
                });
            }
            ImageOutcome::NothingCaptured { tab_id, paste } => {
                self.land_in(origin, |app| app.note_paste_read(&tab_id, paste));
            }
            ImageOutcome::Previewed(built) => self.apply_built_preview(built),
            // The overlay it is for may be open over any project.
            rebuilt @ ImageOutcome::Rebuilt { .. } => self.apply_one_image_outcome(rebuilt),
            ImageOutcome::Opened => {
                self.land_in(origin, |app| {
                    app.state.flash_error("opened in external viewer");
                });
            }
            ImageOutcome::Failed(reason) => {
                self.land_in(origin, |app| app.state.flash_error(reason));
            }
        }
    }

    /// An outcome for the project in view.
    fn apply_one_image_outcome(&mut self, outcome: ImageOutcome) {
        match outcome {
            ImageOutcome::Viewed {
                protocol,
                encoded,
                ext,
                dims,
                origin,
                dark,
            } => {
                let flash = match &origin {
                    ImageOrigin::Far { said, .. } => said.clone(),
                    _ => None,
                };
                // Install the full-screen overlay; the draw blits it.
                self.view.image_view = Some(super::ImageView {
                    protocol: *protocol,
                    encoded: encoded.into(),
                    ext,
                    dims,
                    origin,
                    dark,
                    flash,
                });
            }
            ImageOutcome::Indexed(result) => self.apply_gallery_index(result),
            ImageOutcome::Captured {
                tab_id,
                epoch,
                paste,
                others,
                encoded,
                dims,
            } => {
                self.note_paste_read(&tab_id, paste);
                self.stash_pending_image(tab_id, epoch, paste, others, encoded, dims);
            }
            // Nothing on the clipboard: stay silent. The redraw is already
            // suppressed by the drain — this fires on every paste keystroke, so a
            // frame per press would be a self-inflicted repaint storm at
            // the exact moment the user is typing.
            ImageOutcome::NothingCaptured { tab_id, paste } => self.note_paste_read(&tab_id, paste),
            ImageOutcome::Previewed(built) => self.apply_built_preview(built),
            ImageOutcome::Opened => self.flash_image_status("opened in external viewer"),
            ImageOutcome::Rebuilt { encoded, protocol } => {
                // Closed since, or another is open: that one stays.
                if let (Some(view), Some(protocol)) = (&mut self.view.image_view, protocol)
                    && view.encoded == encoded
                {
                    view.protocol = *protocol;
                    self.view.needs_full_repaint = true;
                }
            }
            ImageOutcome::Failed(reason) => self.flash_image_status(&reason),
        }
    }

    /// File a freshly captured clipboard image against its tab and tell the
    /// user, briefly, that spyc has it.
    ///
    /// The note is a plain status flash, never a popup: this fires while the
    /// user is mid-prompt, and stealing the screen to show them the image they
    /// just chose would be worse than not having the feature.
    fn stash_pending_image(
        &mut self,
        tab_id: String,
        epoch: u64,
        paste: u64,
        others: Option<std::collections::BTreeSet<u32>>,
        encoded: Vec<u8>,
        dims: (u32, u32),
    ) {
        let live = self
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .is_some_and(|tabs| tabs.tabs().iter().any(|tab| tab.info.id == tab_id));
        let current = self
            .state
            .active_project()
            .pane
            .image_capture_epochs
            .get(&tab_id)
            .copied()
            .unwrap_or(0);
        if !live || epoch != current || encoded.len() as u64 > MAX_IMAGE_BYTES {
            return;
        }
        let ring = self
            .state
            .active_project_mut()
            .pane
            .pending_images
            .entry(tab_id)
            .or_default();
        let seq = ring.iter().map(|p| p.seq).max().map_or(1, |last| last + 1);
        let at = ring.partition_point(|p| p.paste <= paste);
        let image = crate::app::state::PendingImage {
            seq,
            encoded: std::sync::Arc::new(encoded),
            dims,
            captured_at: crate::sysinfo::epoch_secs(),
            paste,
            others,
            label: None,
            taken_out: false,
        };
        ring.insert(at, image);
        // Drop the oldest past the cap; the sequence keeps counting so the
        // numbers the user was shown stay meaningful.
        let over = ring
            .len()
            .saturating_sub(crate::app::state::MAX_PENDING_IMAGES_PER_TAB);
        ring.drain(..over);
        let (w, h) = dims;
        self.state
            .flash_info(format!("\u{1f4ce} image {seq} \u{00b7} {w}\u{00d7}{h}"));
    }

    /// Report an image-path message wherever the user is actually looking: the
    /// footer of the pager that has the keyboard when one is open (a diagram is
    /// always opened *from* a pager, perhaps a scrollback below a `D` pager),
    /// the main status bar otherwise (an image file opened from the list has no
    /// pager — the message would be swallowed).
    fn flash_image_status(&mut self, msg: &str) {
        if self.active_pager_ref().is_some() {
            self.set_active_pager_flash(msg.to_string());
        } else {
            self.state.flash_error(msg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2×3 PNG, encoded at test time so the fixture can't drift from what the
    /// decoder expects.
    fn png_2x3() -> Vec<u8> {
        let img = image::DynamicImage::new_rgba8(2, 3);
        let mut buf = std::io::Cursor::new(Vec::new());
        img.write_to(&mut buf, image::ImageFormat::Png)
            .expect("in-memory PNG encode");
        buf.into_inner()
    }

    #[test]
    fn origin_gates_the_mermaid_only_verbs() {
        let m = ImageOrigin::Mermaid {
            source: "graph TD; A-->B".to_string(),
        };
        assert_eq!(m.mermaid_source(), Some("graph TD; A-->B"));
        assert_eq!(m.label(), "mermaid diagram");

        let f = ImageOrigin::File {
            path: PathBuf::from("/tmp/shot.png"),
        };
        assert!(f.mermaid_source().is_none(), "a file has no mermaid source");
        assert_eq!(f.label(), "shot.png", "footer names the file, not the path");
    }

    /// The label must not collapse to an empty string for a path with no file
    /// name — an unnamed footer reads as a rendering bug.
    #[test]
    fn file_label_falls_back_to_the_whole_path() {
        let f = ImageOrigin::File {
            path: PathBuf::from("/"),
        };
        assert_ne!(f.label(), "");
    }

    /// The extension comes from the decoded format, so `s` can't write a `.png`
    /// holding JPEG bytes just because the source file was misnamed.
    #[test]
    fn extension_tracks_the_decoded_format() {
        assert_eq!(ext_for(image::ImageFormat::Jpeg), "jpg");
        assert_eq!(ext_for(image::ImageFormat::Gif), "gif");
        assert_eq!(ext_for(image::ImageFormat::WebP), "webp");
        assert_eq!(ext_for(image::ImageFormat::Png), "png");
    }

    /// Non-image bytes must be refused before `load_from_memory` gets a chance
    /// to interpret them.
    #[test]
    fn non_image_bytes_are_refused() {
        let picker = Picker::halfblocks();
        // `Protocol` isn't `Debug`, so no `expect_err` — match the error out.
        let Err(err) = build_view(b"this is not an image", &picker, 40, 20) else {
            panic!("plain text must not decode as an image");
        };
        assert!(err.contains("not a recognized image format"), "got: {err}");
    }

    #[test]
    fn decodes_and_reports_natural_dimensions() {
        let picker = Picker::halfblocks();
        let Ok((_, ext, dims)) = build_view(&png_2x3(), &picker, 40, 20) else {
            panic!("a valid PNG must decode");
        };
        assert_eq!(ext, "png");
        assert_eq!(dims, (2, 3), "dims are the image's own, not the cell box");
    }

    /// The overlay's footer gives the size of the picture as it is shown, and
    /// `s`, `o` and `b` keep the bytes as they came (#2484).
    #[test]
    fn a_turned_photo_reports_the_size_it_is_shown_at() {
        use crate::fs::picture::test_pictures::{UPRIGHT, exif, jpeg};
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("photo.jpg");
        let photo = jpeg(6, exif(6));
        std::fs::write(&path, &photo).unwrap();
        let op = ImageOpenOp {
            path,
            cols: 40,
            rows: 20,
        };
        let ImageOutcome::Viewed { dims, encoded, .. } =
            open_image_file(op, Some(Picker::halfblocks()))
        else {
            panic!("the photo opens");
        };
        assert_eq!(dims, UPRIGHT);
        assert_eq!(encoded, photo);
    }

    /// A file over the cap is refused from its stat, without being read — the
    /// guard exists to avoid the allocation, so reading first would defeat it.
    /// The fixture is a *sparse* file (`set_len` on a fresh file reserves no
    /// blocks), so this costs no disk.
    #[test]
    fn oversized_file_is_refused_before_the_read() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("huge.png");
        std::fs::File::create(&path)
            .and_then(|f| f.set_len(MAX_IMAGE_BYTES + 1))
            .expect("sparse fixture");
        let out = open_image_file(
            ImageOpenOp {
                path,
                cols: 40,
                rows: 20,
            },
            Some(Picker::halfblocks()),
        );
        match out {
            ImageOutcome::Failed(reason) => {
                assert!(reason.contains("too large"), "got: {reason}");
            }
            _ => panic!("expected an oversized refusal"),
        }
    }

    /// Without a graphics protocol the refusal must still name the way out
    /// rather than dead-ending: a command, as `o` in the list is a mask's key.
    #[test]
    fn no_picker_refuses_with_the_alternative() {
        let out = open_image_file(
            ImageOpenOp {
                path: PathBuf::from("/any.png"),
                cols: 40,
                rows: 20,
            },
            None,
        );
        match out {
            ImageOutcome::Failed(reason) => {
                assert!(reason.contains("no image protocol"), "got: {reason}");
                assert!(reason.contains("open %"), "names the way out: {reason}");
                assert!(!reason.contains("`o`"), "{reason}");
            }
            _ => panic!("expected a refusal without a picker"),
        }
    }

    /// The scratch dir must be private: a symlink pre-planted at a predictable
    /// name is the whole attack, and 0700 is what makes it unplantable.
    #[cfg(unix)]
    #[test]
    fn the_viewer_scratch_dir_is_private_to_this_user() {
        use std::os::unix::fs::PermissionsExt;
        let path = viewer_scratch_path("probe.png").expect("scratch path");
        let dir = path.parent().expect("scratch path has a parent");
        let mode = std::fs::metadata(dir)
            .expect("stat scratch dir")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700, "scratch dir must be user-only, got {mode:o}");
    }

    /// A file for the viewer is `0600` in its `0700` directory, at whatever
    /// umask this process has (`state::private_tests` runs it at each).
    #[cfg(unix)]
    #[test]
    fn the_viewer_files_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let path = write_viewer_file("private-probe.png", b"png").expect("a viewer file");
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let dir = path.parent().expect("the viewer's directory");
        assert_eq!(mode(dir), 0o700, "the viewer's directory is open to others");
        assert_eq!(
            mode(&path),
            0o600,
            "a file for the viewer is open to others"
        );
    }

    /// It must NOT be a predictable path under the shared temp dir — that is
    /// exactly what made the old code plantable.
    #[test]
    fn the_viewer_path_is_not_directly_under_the_shared_temp_dir() {
        let path = viewer_scratch_path("spyc-agent-image-1.png").expect("scratch path");
        assert_ne!(
            path.parent(),
            Some(std::env::temp_dir().as_path()),
            "must sit in a private subdir, not directly in the shared temp dir"
        );
        assert!(
            path.starts_with(std::env::temp_dir()),
            "still under the temp dir"
        );
    }

    /// The stable-name-per-content behaviour the mermaid path relies on:
    /// asking twice for the same name yields the same file, so re-opening a
    /// diagram reuses it instead of littering.
    #[test]
    fn the_same_name_maps_to_the_same_file() {
        let a = viewer_scratch_path("same.png").expect("scratch path");
        let b = viewer_scratch_path("same.png").expect("scratch path");
        assert_eq!(a, b);
        let c = viewer_scratch_path("other.png").expect("scratch path");
        assert_ne!(a, c);
    }

    /// A missing file reports the path — a bare "No such file or directory"
    /// naming nothing is the failure mode AGENTS.md calls out.
    #[test]
    fn missing_file_names_the_path() {
        let picker = Picker::halfblocks();
        let out = open_image_file(
            ImageOpenOp {
                path: PathBuf::from("/nonexistent/spyc-probe.png"),
                cols: 40,
                rows: 20,
            },
            Some(picker),
        );
        match out {
            ImageOutcome::Failed(reason) => {
                assert!(reason.contains("spyc-probe.png"), "got: {reason}");
            }
            _ => panic!("expected a failure for a missing file"),
        }
    }

    #[test]
    fn compressed_images_with_excessive_dimensions_fail_before_raster_allocation() {
        let mut bytes = Vec::new();
        let image = image::RgbaImage::new(16_385, 1);
        image::DynamicImage::ImageRgba8(image)
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        let error = build_view(&bytes, &Picker::halfblocks(), 40, 20)
            .err()
            .expect("dimension limit");
        assert!(error.contains("limit"), "{error}");
        assert!(build_view(b"not an image", &Picker::halfblocks(), 40, 20).is_err());
    }
}
