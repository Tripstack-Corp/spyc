//! A remote agent tab's images and transcript (#2182), through its
//! host's connection (`pane::jar::remote::far_files`), never this
//! machine's files.
//!
//! - **Paste.** A remote agent's paste key isn't forwarded (its own clipboard
//!   read finds nothing on a headless host). spyc reads the clipboard image
//!   here, pushes it into the far `~/.cache/spyc/xfer/<tab id>/`, and types
//!   its far path into the tab in a bracketed paste, which Claude Code takes
//!   as an image attachment. The image also joins the tab's unsent images,
//!   as a local paste does, so `^a g` shows it.
//! - **`^a g`.** The gallery reads the far transcript: the far Claude Code
//!   home, resolved there, the tab's project directory in it, and the pinned
//!   session or the newest. A copy is kept in the state folder for the
//!   gallery to open images from.
//! - **The agent HUD.** [`FarHud`] follows the far transcript of the HUD's
//!   session with a bounded `tail -f` through the connection
//!   (`far_files::FarTail`), folded by the same reducer as a local one. Its
//!   own output wakes it, never a clock; it ends with its collector (the
//!   tab's binding) or its link, and a lost link keeps the last metrics,
//!   marked stale. A remote session's subagents and organization aren't
//!   read.
//!
//! A host spyc has no connection to, or a far path outside the allow-list,
//! is said in a flash; nothing falls back to a local file.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use crate::agent::claude_metrics::{self, Availability, Reducer};
use crate::pane::jar::remote::far_files::{FarTail, TailState};

use super::image_ops::{
    ClipboardCaptureOp, ImageOutcome, TranscriptIndexOp, TranscriptIndexResult,
};
use super::state::ProjectId;
use super::{App, Effect, PaneInput, PaneTarget};
use crate::clipboard::ClipboardImage;
use crate::pane::jar::remote::far_files;

/// A remote paste, pushed, for the drain to type.
#[derive(Debug)]
pub struct Pushed {
    pub tab_id: String,
    pub epoch: u64,
    pub encoded: Vec<u8>,
    pub dims: (u32, u32),
    pub host: String,
    pub path: String,
}

/// Numbers this spyc's pushed images, so two pastes in a second differ.
static PASTES: AtomicU64 = AtomicU64::new(0);

/// Push the image `read` found to `op`'s host and say where it went. Runs on
/// the detached worker. A remote paste is the user's own act, so an empty
/// clipboard or a host spyc can't reach says so.
pub fn far_paste(
    op: ClipboardCaptureOp,
    read: Result<Option<ClipboardImage>, String>,
) -> ImageOutcome {
    let Some(host) = op.far else {
        return ImageOutcome::NothingCaptured;
    };
    let (encoded, dims) = match read {
        Ok(Some(image)) => image,
        Ok(None) => {
            return ImageOutcome::Failed(format!("{host}: no image on the clipboard to paste"));
        }
        Err(e) => {
            return ImageOutcome::Failed(format!("{host}: can't read the clipboard: {e}"));
        }
    };
    let Some(far) = far_files::connected(&host) else {
        return ImageOutcome::Failed(format!(
            "{host}: no connection to it, so the image wasn't pasted"
        ));
    };
    let name = format!(
        "paste-{}-{}.png",
        crate::sysinfo::epoch_secs(),
        PASTES.fetch_add(1, Ordering::Relaxed)
    );
    match far_files::push(&*far, &op.tab_id, &name, &encoded) {
        Ok(path) => ImageOutcome::PushedFar {
            tab_id: op.tab_id,
            epoch: op.epoch,
            encoded,
            dims,
            host,
            path,
        },
        Err(e) => ImageOutcome::Failed(format!("{host}: the image wasn't pasted: {e:#}")),
    }
}

/// Index the far transcript of `op`'s tab on `host`. Runs on the detached
/// worker.
pub fn index_far_transcript(op: TranscriptIndexOp, host: &str) -> ImageOutcome {
    let path =
        far_transcript_copy(&op, host).map_err(|e| format!("{}: {host}: {e:#}", op.agent_name));
    let images = path.as_ref().map_or_else(
        |_| Vec::new(),
        |p| crate::state::transcript_images::index(p),
    );
    ImageOutcome::Indexed(TranscriptIndexResult {
        request_id: op.request_id,
        tab_id: op.tab_id,
        path,
        images,
    })
}

/// The far transcript of `op`'s tab, read through `host`'s connection into
/// a private copy in the state folder, by the tab's id.
fn far_transcript_copy(op: &TranscriptIndexOp, host: &str) -> anyhow::Result<PathBuf> {
    anyhow::ensure!(
        matches!(
            op.spec.format,
            crate::state::transcript_images::Format::Claude
        ),
        "spyc reads a remote transcript of Claude Code only"
    );
    let cwd = op
        .query
        .cwd
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("the tab's folder isn't text"))?;
    FarTranscript {
        host: host.to_string(),
        tab_id: op.tab_id.clone(),
        claude_home: op.query.claude_home.reported.clone(),
        cwd: cwd.to_string(),
        session_id: op.query.session_id.clone(),
        store: crate::state::state_root(),
    }
    .copy()
}

/// Where a remote Claude Code tab's transcript is on its host: what `^a g`
/// and `^a v` read there, never this machine's files.
#[derive(Debug, Clone)]
pub(super) struct FarTranscript {
    pub host: String,
    pub tab_id: String,
    /// The tab's own Claude Code home as its hooks reported it, a far path.
    pub claude_home: Option<PathBuf>,
    /// The program's directory on its host.
    pub cwd: String,
    pub session_id: Option<String>,
    /// spyc's state folder, where the copy is kept: resolved by the caller,
    /// as a worker's thread may not know it.
    pub store: Option<PathBuf>,
}

impl FarTranscript {
    /// The transcript, read through the host's connection into a private
    /// copy in the state folder, by the tab's id. Its session's own file
    /// wherever the far Claude Code filed it; with no session, the newest in
    /// the directory's project.
    pub(super) fn copy(&self) -> anyhow::Result<PathBuf> {
        let far = far_files::connected(&self.host)
            .ok_or_else(|| anyhow::anyhow!("no connection to it"))?;
        let homes = far_files::homes(&*far)?;
        let claude = self
            .claude_home
            .as_ref()
            .and_then(|p| p.to_str())
            .filter(|p| p.starts_with('/'))
            .map_or(homes.claude, str::to_string);
        let found = match self.session_id.as_deref() {
            Some(session) => far_files::session_transcript(&*far, &claude, session)?,
            None => far_files::claude_transcript(&*far, &claude, &self.cwd, None)?,
        };
        let path = found.ok_or_else(|| anyhow::anyhow!("no transcript found for this session"))?;
        let bytes = far_files::read(&*far, &path, far_files::MAX_READ_BYTES)?;
        let dir = self
            .store
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("no state folder to keep a copy in"))?
            .join("remote-transcripts");
        crate::state::private::make_dir(&dir)?;
        let copy = dir.join(format!("{}.jsonl", far_name(&self.tab_id)));
        crate::state::private::write(&copy, &bytes)?;
        Ok(copy)
    }
}

/// A tab id as a file name: anything but letters, digits and `-` as `-`.
fn far_name(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

/// What a far follower has folded: the session's metrics, and whether they
/// changed since the HUD last took them.
struct Folded {
    binding: claude_metrics::Binding,
    reducer: Reducer,
    changed: bool,
}

/// A remote Claude Code session's HUD feed: its far transcript followed
/// through its host's connection.
pub(in crate::app) struct FarHud {
    tail: FarTail,
    folded: Arc<Mutex<Folded>>,
    stale_said: bool,
}

impl FarHud {
    /// Find `binding`'s far transcript on `host` and follow it; `wake` after
    /// each read. Runs on the collector's worker.
    pub(in crate::app) fn start(
        binding: claude_metrics::Binding,
        host: &str,
        wake: impl Fn() + Send + 'static,
    ) -> Result<Self, Availability> {
        let far = far_files::connected(host).ok_or(Availability::WatchFailed)?;
        let homes = far_files::homes(&*far).map_err(|_| Availability::Unreadable)?;
        let path = far_files::session_transcript(&*far, &homes.claude, &binding.session_id)
            .map_err(|_| Availability::Unreadable)?
            .ok_or(Availability::Missing)?;
        let session = binding.session_id.clone();
        let folded = Arc::new(Mutex::new(Folded {
            binding,
            reducer: Reducer::default(),
            changed: false,
        }));
        let fold = Arc::clone(&folded);
        let line = move |line: &[u8]| {
            let Ok(value) = serde_json::from_slice(line) else {
                return;
            };
            if let Some(event) = claude_metrics::records::decode(&value, &session) {
                let mut f = fold.lock().unwrap_or_else(PoisonError::into_inner);
                f.reducer.fold(event);
                f.changed = true;
            }
        };
        let tail =
            FarTail::follow(&*far, &path, line, wake).map_err(|_| Availability::WatchFailed)?;
        Ok(Self {
            tail,
            folded,
            stale_said: false,
        })
    }

    /// What changed since the last take: new metrics, or once, a lost link
    /// with the last ones kept.
    pub(in crate::app) fn take(&mut self) -> Option<claude_metrics::Update> {
        let mut f = self.folded.lock().unwrap_or_else(PoisonError::into_inner);
        let availability = match self.tail.state() {
            TailState::Stale(_) if !self.stale_said => {
                self.stale_said = true;
                Availability::Stale
            }
            TailState::Following if f.changed => Availability::Available,
            TailState::Stale(_) | TailState::Ended | TailState::Following => return None,
        };
        f.changed = false;
        Some(claude_metrics::Update {
            binding: f.binding.clone(),
            availability,
            tail_only: false,
            snapshot: f.reducer.snapshot(),
        })
    }

    /// Bytes read, for diagnostics.
    pub(in crate::app) fn work(&self) -> (u64, u64) {
        (self.tail.offset(), 0)
    }
}

impl App {
    /// The host the tab `pane_id`'s program runs on, when it runs on another.
    pub(super) fn far_host_of(&self, pane_id: &str) -> Option<String> {
        let tabs = self.runtime.project().pane_tabs.as_ref()?;
        tabs.tabs()
            .iter()
            .find(|entry| entry.info.id == pane_id)?
            .pane
            .host
            .remote_jar()
            .map(|jar| jar.host.clone())
    }

    /// The host the active tab's program runs on, when it runs on another.
    pub(super) fn active_far_host(&self) -> Option<String> {
        let tabs = self.runtime.project().pane_tabs.as_ref()?;
        tabs.tabs()
            .get(tabs.active_index())?
            .pane
            .host
            .remote_jar()
            .map(|jar| jar.host.clone())
    }

    /// Type a pushed image's far path into its tab, and keep the image with
    /// the tab's unsent ones. Only into the tab the user is in: one they left
    /// meanwhile, or another project's, keeps the image and is told the path.
    pub(super) fn land_far_paste(&mut self, origin: ProjectId, pushed: Pushed) -> Vec<Effect> {
        let Pushed {
            tab_id,
            epoch,
            encoded,
            dims,
            host,
            path,
        } = pushed;
        let untyped = format!("image put on {host} at {path}, not typed: its tab isn't in view");
        if origin != self.state.active {
            self.land_in(origin, |app| {
                app.stash_pending_image(tab_id, epoch, encoded, dims);
                app.state.flash_info(untyped);
            });
            return Vec::new();
        }
        let bracketed = self.runtime.project().pane_tabs.as_ref().and_then(|tabs| {
            let entry = tabs.tabs().get(tabs.active_index())?;
            (entry.info.id == tab_id).then(|| entry.pane.bracketed_paste_enabled())
        });
        let Some(bracketed) = bracketed else {
            self.stash_pending_image(tab_id, epoch, encoded, dims);
            self.state.flash_info(untyped);
            return Vec::new();
        };
        let bytes = match far_files::typed_path(&path, bracketed) {
            Ok(bytes) => bytes,
            Err(e) => {
                self.state.flash_error(format!("{host}: {e:#}"));
                return Vec::new();
            }
        };
        self.stash_pending_image(tab_id, epoch, encoded, dims);
        vec![Effect::SendToPane {
            target: PaneTarget::Active,
            input: PaneInput::Paste { bytes, text: path },
            on_ok: None,
            err_prefix: Some("remote paste"),
        }]
    }
}
