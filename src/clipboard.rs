//! Cross-platform clipboard helpers for spyc's yank features.
//!
//! `copy(text)` / `paste()` are the **local-helper** tier: a subprocess that
//! owns the clipboard of the machine spyc is running on. The platform cascade:
//!
//! - macOS → `pbcopy` / `pbpaste` (built-in).
//! - Linux → `wl-copy` if `$WAYLAND_DISPLAY` is set, then
//!   `xclip -selection clipboard`, then `xsel -ib`. The X11 pair is gated on
//!   `$DISPLAY`: without it they exit non-zero after spawning, so the cascade
//!   would report an unhelpful failure instead of moving on. Returns a clear
//!   `NotFound` error naming the installable helpers when none succeed.
//! - Other platforms → `Unsupported`.
//!
//! [`helper`] runs a copy's helper and says when it has the text. A paste's is
//! bounded by [`PASTE_READ_BUDGET`].
//!
//! Two other tiers live here and are NOT this cascade:
//!
//! - **OSC 52** (`osc52_copy`), which reaches the terminal the user is actually
//!   sitting at rather than the host spyc runs on. Over SSH that is the only
//!   tier that can work, which is why `app::clipboard::deliver_clipboard` — not
//!   this module — decides which tiers run.
//! - **Images** (`arboard` + `image`), for `y` on a picture and the paste-capture
//!   ring. So this module does have external crate dependencies, unlike the
//!   fork-exec-only version it started as.

use std::io::{self, Read, Write};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub mod helper;
use helper::{Copied, Copying, Group};

/// Test-only override: when set, `copy` spawns this binary instead of resolving
/// a platform clipboard helper, so unit tests can inject a stub without mutating
/// process-global env vars.
///
/// Process-global rather than a thread-local, and for the same reason
/// [`PASTE_STUB`] is: the write it stands in for runs on a **worker thread**,
/// which is exactly the property under test. A thread-local cannot reach there.
#[cfg(test)]
static CLIPBOARD_OVERRIDE: std::sync::RwLock<Option<std::path::PathBuf>> =
    std::sync::RwLock::new(None);

/// Serializes clipboard-stub installation, so two tests can't read each other's.
#[cfg(test)]
static CLIPBOARD_OVERRIDE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Test-only stand-in for the clipboard: `paste` sleeps `delay`, then returns
/// `text` instead of spawning a helper. `delay` is what lets a test watch the
/// read happen *somewhere else* — see `App::spawn_clipboard_read`.
#[cfg(test)]
#[derive(Clone)]
struct PasteStub {
    delay: Duration,
    text: String,
}

#[cfg(test)]
static PASTE_STUB: std::sync::RwLock<Option<PasteStub>> = std::sync::RwLock::new(None);

/// Serializes stub installation. Unlike `CLIPBOARD_OVERRIDE`, this one cannot be
/// a thread-local: the read it stands in for runs on a worker thread, which is
/// exactly the property under test. Process-global state needs the lock so two
/// tests can't read each other's stub; nothing else in the suite calls `paste`.
#[cfg(test)]
static PASTE_STUB_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Test-only: run `body` with [`paste`] returning `text` after `delay`.
#[cfg(test)]
pub fn with_paste_stub<R>(delay: Duration, text: &str, body: impl FnOnce() -> R) -> R {
    // The guard takes the lock BEFORE the stub is installed and holds it for the
    // whole body, so a concurrent test can neither see nor replace this stub.
    let _g = std::mem::DropGuard::new(
        PASTE_STUB_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        |_lock| {
            *PASTE_STUB
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        },
    );
    *PASTE_STUB
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(PasteStub {
        delay,
        text: text.to_string(),
    });
    body()
}

/// Test-only: run `body` with [`paste`] returning `text` immediately.
#[cfg(test)]
pub fn with_paste_override<R>(text: &str, body: impl FnOnce() -> R) -> R {
    with_paste_stub(Duration::ZERO, text, body)
}

/// Test-only: run `body` with the clipboard helper pinned to `bin`.
/// The override is unwound when `body` returns *or panics* (RAII).
#[cfg(test)]
pub fn with_clipboard_override<R>(bin: &std::path::Path, body: impl FnOnce() -> R) -> R {
    let _g = std::mem::DropGuard::new(
        CLIPBOARD_OVERRIDE_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        |_lock| {
            *CLIPBOARD_OVERRIDE
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        },
    );
    *CLIPBOARD_OVERRIDE
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(bin.to_path_buf());
    body()
}

/// Test-only stand-in for the clipboard's image, or for there being none.
#[cfg(test)]
#[derive(Clone)]
struct ImageStub(Option<ClipboardImage>);

/// What [`read_image`] answers in a test, process-global for the reason
/// [`PASTE_STUB`] is.
#[cfg(test)]
static IMAGE_STUB: std::sync::RwLock<Option<ImageStub>> = std::sync::RwLock::new(None);

/// Serializes [`with_image`]: another test's waits for this one's body to end.
#[cfg(test)]
static IMAGE_STUB_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Test-only: run `body` with [`read_image`] returning `image`.
#[cfg(test)]
pub fn with_image<R>(image: Option<ClipboardImage>, body: impl FnOnce() -> R) -> R {
    let set = |to| {
        *IMAGE_STUB
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = to;
    };
    let _g = std::mem::DropGuard::new(
        IMAGE_STUB_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        |_lock| set(None),
    );
    set(Some(ImageStub(image)));
    body()
}

/// What a test has take a copied picture in the clipboard's place.
#[cfg(test)]
type ImagePut =
    std::sync::Arc<dyn Fn(&arboard::ImageData<'static>) -> Result<(), String> + Send + Sync>;

/// Where [`copy_image`] puts a picture in a test, process-global for the reason
/// [`PASTE_STUB`] is.
#[cfg(test)]
static IMAGE_PUT: std::sync::RwLock<Option<ImagePut>> = std::sync::RwLock::new(None);

/// Serializes [`with_image_copies`]: another test's waits for this one's body to end.
#[cfg(test)]
static IMAGE_PUT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Test-only: run `body` with each picture that is copied handed to `put`.
#[cfg(test)]
pub fn with_image_copies<R>(
    put: impl Fn(&arboard::ImageData<'static>) -> Result<(), String> + Send + Sync + 'static,
    body: impl FnOnce() -> R,
) -> R {
    let set = |to| {
        *IMAGE_PUT
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = to;
    };
    let _g = std::mem::DropGuard::new(
        IMAGE_PUT_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        |_lock| set(None),
    );
    set(Some(std::sync::Arc::new(put)));
    body()
}

/// Read the system clipboard as text — the middle-click paste source.
///
/// Shell-based for the same reason [`copy`] is (no crate dependency, mirroring
/// the in-tree fork-exec pattern), and the helper list is `copy`'s in reverse:
/// `pbpaste` on macOS; `wl-paste`/`xclip -o`/`xsel -ob` on Linux, tried in the
/// same order so a session that copies with one tool pastes with it too.
///
/// A spawn that reports `NotFound` falls through to the next candidate; any other
/// error from a helper that *did* run is returned, so the user sees the real
/// problem rather than a generic "no clipboard helper".
pub fn paste() -> io::Result<String> {
    #[cfg(test)]
    {
        // Clone out before sleeping — holding the read lock across the delay
        // would make the next test's stub install wait on this worker.
        let stub = PASTE_STUB
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(stub) = stub {
            std::thread::sleep(stub.delay);
            return Ok(stub.text);
        }
    }
    paste_impl()
}

#[cfg(target_os = "macos")]
fn paste_impl() -> io::Result<String> {
    capture("pbpaste", &[])
}

#[cfg(target_os = "linux")]
fn paste_impl() -> io::Result<String> {
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let mut candidates: Vec<(&str, &[&str])> = Vec::new();
    if wayland {
        // `-n` so wl-paste doesn't append a newline the user never copied.
        candidates.push(("wl-paste", &["-n"]));
    }
    candidates.push(("xclip", &["-selection", "clipboard", "-o"]));
    candidates.push(("xsel", &["-ob"]));

    let mut last: Option<io::Error> = None;
    for (prog, args) in candidates {
        match capture(prog, args) {
            Ok(text) => return Ok(text),
            Err(e) if e.kind() == io::ErrorKind::NotFound => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "no clipboard helper found (install wl-clipboard, xclip, or xsel)",
        )
    }))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn paste_impl() -> io::Result<String> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "clipboard paste is not supported on this platform",
    ))
}

/// How long a clipboard READ waits for its helper before killing it. It runs on
/// a worker (`App::spawn_clipboard_read`), so the only cost of waiting is how late
/// the failure is reported. What this bounds is the *leak* — `xclip -o` blocks until
/// the selection owner transfers, and a wedged owner would otherwise pin a
/// thread and a child process for the rest of the session, one pair per middle
/// click.
const PASTE_READ_BUDGET: Duration = Duration::from_secs(5);

/// Between two looks at whether that helper has ended.
const PASTE_POLL_INTERVAL: Duration = Duration::from_millis(10);

/// Read `pipe` to EOF on its own thread.
///
/// Both of the child's pipes must be drained *concurrently*: reading one to the
/// end while the other fills deadlocks, and a full pipe also stops the helper
/// exiting — which would read as a timeout on a perfectly healthy helper.
fn drain_pipe<R: Read + Send + 'static>(pipe: Option<R>) -> std::sync::mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut p) = pipe {
            let _ = p.read_to_end(&mut buf);
        }
        let _ = tx.send(buf);
    });
    rx
}

/// Run `prog args` and return its stdout as a lossy `String`. A non-zero exit is
/// an error carrying the helper's stderr, so a broken `$DISPLAY` reads as itself
/// rather than as an empty paste.
///
/// Bounded by [`PASTE_READ_BUDGET`]: a helper that never answers is killed and
/// reported as `TimedOut` rather than waited out. `Command::output()` cannot do
/// this — it blocks until the child exits — so the wait is a `try_wait` poll
/// against a deadline.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn capture(prog: &str, args: &[&str]) -> io::Result<String> {
    let mut command = Command::new(prog);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = crate::fork_lock::forking(|| command.spawn())?;
    let stdout = drain_pipe(child.stdout.take());
    let stderr = drain_pipe(child.stderr.take());

    let budget = PASTE_READ_BUDGET;
    let deadline = Instant::now() + budget;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            // Kill and reap: the point of the budget is that neither the child
            // nor its reader threads outlive the read that started them.
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("{prog} did not answer within {}s", budget.as_secs_f32()),
            ));
        }
        std::thread::sleep(PASTE_POLL_INTERVAL);
    };

    // The child is gone, so both pipes are at EOF and these land immediately —
    // bounded anyway, because a grandchild that inherited a pipe holds it open.
    let out = stdout.recv_timeout(budget).unwrap_or_default();
    if status.success() {
        return Ok(String::from_utf8_lossy_owned(out));
    }
    let err = stderr.recv_timeout(budget).unwrap_or_default();
    let msg = String::from_utf8_lossy(&err).trim().to_string();
    Err(io::Error::other(if msg.is_empty() {
        format!("{prog} failed")
    } else {
        format!("{prog}: {msg}")
    }))
}

/// Copy an image to the system clipboard (the image-pager `y` verb), in the turn
/// `copying` gets. It decodes the image, which takes a second or more for a large
/// photo, so it is for a worker.
///
/// Text (below) stays shell-based, but there's no portable shell helper for
/// image clipboard, so this uses `arboard`. macOS works cleanly; on Linux the
/// image is only held while spyc runs (X11/Wayland clipboards don't persist
/// after the owning process exits without a clipboard manager).
pub fn copy_image(encoded: &[u8], copying: &mut Copying) -> io::Result<Copied> {
    copying.without_a_helper(
        || pixels_of(encoded).map_err(io::Error::other),
        |pixels| put_image(pixels).map_err(io::Error::other),
    )
}

fn put_image(data: arboard::ImageData<'static>) -> Result<(), String> {
    #[cfg(test)]
    {
        let put = IMAGE_PUT.read();
        let put = put
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(put) = put {
            return put(&data);
        }
    }
    arboard::Clipboard::new()
        .and_then(|mut cb| cb.set_image(data))
        .map_err(|e| e.to_string())
}

/// The pixels a copy of the image `encoded` puts on the clipboard, which holds
/// a picture and no tags.
fn pixels_of(encoded: &[u8]) -> Result<arboard::ImageData<'static>, String> {
    let img = crate::fs::picture::decode(encoded)?.0.to_rgba8();
    Ok(arboard::ImageData {
        width: img.width() as usize,
        height: img.height() as usize,
        bytes: std::borrow::Cow::Owned(img.into_raw()),
    })
}

/// A clipboard image: PNG bytes plus its natural pixel size.
pub type ClipboardImage = (Vec<u8>, (u32, u32));

/// Read an image off the system clipboard, re-encoded as PNG.
///
/// `Ok(None)` means "the clipboard holds no image" — the overwhelmingly common
/// case when this fires on a paste keystroke, and not a failure worth telling
/// the user about.
///
/// **Runs on a worker, never the loop.** `arboard` hands back raw RGBA (33 MB
/// for a 4K screenshot), so this allocates heavily and then spends real time
/// encoding. Verified safe off the main thread on macOS: a clipboard image
/// round-trips exactly from a spawned thread, ~3 ms at 3840×2160 for the read.
///
/// Encoding uses fast compression deliberately — this is a transient preview
/// cache, and a smaller file isn't worth a second of a worker's time.
///
/// Over SSH this reads the *server's* clipboard, the same asymmetry OSC 52
/// exists to solve for the write direction. That's the right behaviour here:
/// the agent running in the pane reads that same clipboard, so spyc sees
/// exactly what the agent saw.
pub fn read_image() -> Result<Option<ClipboardImage>, String> {
    #[cfg(test)]
    {
        let stub = IMAGE_STUB
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(ImageStub(image)) = stub {
            return Ok(image);
        }
    }
    let img = match arboard::Clipboard::new().and_then(|mut cb| cb.get_image()) {
        Ok(img) => img,
        // Every "nothing usable there" shape — no image, empty clipboard, an
        // unsupported flavour — is the same non-event to the caller.
        Err(arboard::Error::ContentNotAvailable | arboard::Error::ClipboardNotSupported) => {
            return Ok(None);
        }
        Err(e) => return Err(format!("clipboard: {e}")),
    };
    let (w, h) = (
        u32::try_from(img.width).map_err(|_| "clipboard image too wide".to_string())?,
        u32::try_from(img.height).map_err(|_| "clipboard image too tall".to_string())?,
    );
    let buf: image::RgbaImage = image::ImageBuffer::from_raw(w, h, img.bytes.into_owned())
        .ok_or_else(|| "clipboard image dimensions don't match its bytes".to_string())?;
    let mut out = std::io::Cursor::new(Vec::new());
    image::ImageEncoder::write_image(
        image::codecs::png::PngEncoder::new_with_quality(
            &mut out,
            image::codecs::png::CompressionType::Fast,
            image::codecs::png::FilterType::NoFilter,
        ),
        &buf,
        w,
        h,
        image::ExtendedColorType::Rgba8,
    )
    .map_err(|e| format!("png encode: {e}"))?;
    Ok(Some((out.into_inner(), (w, h))))
}

/// The largest payload spyc will hand to OSC 52.
///
/// xterm's own limit is ~74 994 bytes of base64 and several terminals inherit it;
/// tmux caps at 1 MB only with `set-clipboard on`. A payload over the limit is
/// silently *truncated* by some terminals and dropped entirely by others, and a
/// half-pasted selection is worse than a clear failure — so past this the yank is
/// refused with a message rather than gambling.
///
/// Refused, NOT fallen back to the local helper. Under `via = "auto"` over SSH —
/// the case OSC 52 exists for — the local helper isn't enabled, and writing the
/// *server's* clipboard would not be a useful fallback anyway. Only
/// `via = "both"` has a second mechanism to reach.
const OSC52_MAX_BASE64: usize = 74_994;

/// Ask the TERMINAL to set the clipboard, via OSC 52.
///
/// This is the half that works over SSH: the escape travels back up the same
/// connection the UI is drawn on, so the text lands on the clipboard of the machine
/// the user is actually typing at. `pbcopy`/`xclip` set the clipboard of whatever
/// host spyc runs on, which over SSH is the *server* — text the user can never
/// paste.
///
/// `Err` when the payload is too large to send safely ([`OSC52_MAX_BASE64`]) — the
/// caller reports it; there is no fallback unless `via = "both"` enabled one.
/// Success here means "the sequence was written", not "the terminal honoured it":
/// OSC 52 is write-only with no reply, and support varies (kitty/WezTerm/iTerm2/
/// Ghostty/Alacritty yes; tmux needs `set -g set-clipboard on`; some terminals gate
/// it deliberately, since a remote host writing your clipboard is a real risk).
/// That unverifiability is exactly why `Auto` still prefers the local helper when
/// there's no SSH session to justify the trade.
pub fn copy_osc52(text: &str) -> Result<(), String> {
    let seq = osc52_sequence(text, crate::terminal::named::in_tmux())?;
    let mut out = crate::term_out::TermOut::default();
    out.write_all(seq.as_bytes())
        .and_then(|()| out.flush())
        .map_err(|e| format!("osc52: {e}"))
}

/// Build the OSC 52 byte sequence for `text`. Pure — `in_tmux` is passed so tests
/// exercise both modes without touching the process-global `TMUX`, the
/// `term_title::wrap` / `notifications::osc9_sequence` template.
///
/// No sanitizing step is needed, unlike OSC 9's message: the payload is base64, so
/// it cannot contain an `\x1b` or `\x07` to close the sequence early and inject
/// escapes. Encoding *is* the escaping — which is why the raw text is never written
/// through.
fn osc52_sequence(text: &str, in_tmux: bool) -> Result<String, String> {
    use base64::Engine as _;
    let encoded = base64::engine::general_purpose::STANDARD.encode(text.as_bytes());
    if encoded.len() > OSC52_MAX_BASE64 {
        return Err(format!(
            "selection too large for OSC 52 ({} bytes base64, limit {OSC52_MAX_BASE64})",
            encoded.len()
        ));
    }
    // `c` = the CLIPBOARD selection (not the X11 primary). BEL-terminated, which
    // more terminals accept than ST.
    let inner = format!("\x1b]52;c;{encoded}\x07");
    Ok(if in_tmux {
        // tmux eats escapes aimed at itself; DCS passthrough forwards them to the
        // outer terminal, with inner ESCs doubled.
        format!("\x1bPtmux;{}\x1b\\", inner.replace('\x1b', "\x1b\x1b"))
    } else {
        inner
    })
}

/// Resolve a user clipboard-command override: `$SPYC_CLIPBOARD` if set and
/// non-empty, else `config_command` if non-empty, else `None`. Env wins over
/// config, matching how other spyc envs layer over static config.
///
/// `copy()` calls this with `config_command: None` — it's a leaf module (see
/// AGENTS.md's "dependency direction one-way": `app` depends on this module,
/// never the reverse), so it can honour `$SPYC_CLIPBOARD` but not
/// `[clipboard].command`. `deliver_clipboard` (which does have config access)
/// passes the config value through, so both sources are checked exactly once
/// from there.
pub fn resolve_override(config_command: Option<&str>) -> Option<String> {
    crate::envset::var("SPYC_CLIPBOARD")
        .filter(|s| !s.is_empty())
        .or_else(|| {
            config_command
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
        })
}

/// Run a user-supplied clipboard command verbatim and pipe `text` to its
/// stdin. Whitespace-split into argv — no shell features, same contract as
/// `$EDITOR`/`$PAGER` resolution in `src/shell/mod.rs` (wrap it in a script if
/// you need pipes/redirection/etc). It runs in spyc's own process group, so that it
/// can use the terminal.
pub fn copy_via_user_command(
    cmd: &str,
    text: &Arc<String>,
    copying: &mut Copying,
    taken: &mut dyn FnMut(),
) -> io::Result<Copied> {
    let mut parts = cmd.split_whitespace();
    let Some(prog) = parts.next() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "clipboard command is empty",
        ));
    };
    let args: Vec<&str> = parts.collect();
    helper::run(Group::Spycs, prog, &args, text, copying, taken)
}

/// Write `text` to the system clipboard. It returns once the helper has ended,
/// which one that serves the text does much later: `taken` is called as soon as
/// such a one has it ([`helper::run`]).
pub fn copy(
    text: &Arc<String>,
    copying: &mut Copying,
    taken: &mut dyn FnMut(),
) -> io::Result<Copied> {
    #[cfg(test)]
    {
        let stub = CLIPBOARD_OVERRIDE
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(p) = stub {
            // Route the override through `/bin/sh <script>` rather
            // than execve'ing the script directly. Direct exec of a
            // just-written file intermittently trips
            // `Text file busy (os error 26)` on Linux even after
            // `fs::write` has returned — the kernel can still hold a
            // writer reference long enough to race the next exec.
            // sh opens the file for reading, so the busy-text race
            // goes away.
            let path = p.to_string_lossy().into_owned();
            return helper::run(
                Group::Its,
                "/bin/sh",
                &[path.as_str()],
                text,
                copying,
                taken,
            );
        }
    }
    if let Some(cmd) = resolve_override(None) {
        return copy_via_user_command(&cmd, text, copying, taken);
    }
    copy_impl(text, copying, taken)
}

#[cfg(target_os = "macos")]
fn copy_impl(
    text: &Arc<String>,
    copying: &mut Copying,
    taken: &mut dyn FnMut(),
) -> io::Result<Copied> {
    helper::run(Group::Its, "pbcopy", &[], text, copying, taken)
}

#[cfg(target_os = "linux")]
fn copy_impl(
    text: &Arc<String>,
    copying: &mut Copying,
    taken: &mut dyn FnMut(),
) -> io::Result<Copied> {
    // ENOENT (helper not installed) → fall through to the next
    // candidate. Any other error from a helper that *did* run is
    // returned immediately so the user sees the real problem instead
    // of a generic "no clipboard helper available".
    let mut try_one = |prog: &str, args: &[&str]| {
        let copied = helper::run(Group::Its, prog, args, text, copying, taken);
        let is_there = |e: &io::Error| e.kind() != io::ErrorKind::NotFound;
        copied.as_ref().err().is_none_or(is_there).then_some(copied)
    };

    if std::env::var_os("WAYLAND_DISPLAY").is_some()
        && let Some(r) = try_one("wl-copy", &[])
    {
        return r;
    }
    if std::env::var_os("DISPLAY").is_some() {
        if let Some(r) = try_one("xclip", &["-selection", "clipboard"]) {
            return r;
        }
        if let Some(r) = try_one("xsel", &["-ib"]) {
            return r;
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "no clipboard helper available — install xclip, xsel, or wl-copy",
    ))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn copy_impl(
    _text: &Arc<String>,
    _copying: &mut Copying,
    _taken: &mut dyn FnMut(),
) -> io::Result<Copied> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "clipboard not supported on this platform",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::child_io::retry_text_busy;
    use std::fs;

    /// The clipboard takes pixels and no tag, so a photo is copied the way it
    /// is shown (#2484).
    #[test]
    fn a_photo_is_copied_the_right_way_up() {
        use crate::fs::picture::test_pictures::{QUARTERS, UPRIGHT, exif, jpeg, quarters};
        let copied = pixels_of(&jpeg(6, exif(6))).unwrap();
        let (w, h) = (copied.width as u32, copied.height as u32);
        assert_eq!((w, h), UPRIGHT);
        let pixels = image::RgbaImage::from_raw(w, h, copied.bytes.into_owned()).unwrap();
        let picture = image::DynamicImage::from(pixels).to_rgb8();
        assert_eq!(quarters(&picture), QUARTERS);
    }

    /// [`copy`] on its own: whether its text was taken.
    fn copy_alone(text: &str) -> io::Result<Copied> {
        let mut copying = Arc::<helper::Copies>::default().begin();
        copy(&Arc::new(text.to_owned()), &mut copying, &mut || {})
    }

    fn user_command_alone(cmd: &str, text: &str) -> io::Result<Copied> {
        let mut copying = Arc::<helper::Copies>::default().begin();
        copy_via_user_command(cmd, &Arc::new(text.to_owned()), &mut copying, &mut || {})
    }

    #[test]
    fn paste_via_override_returns_the_injected_text() {
        with_paste_override("hello \u{1f336}", || {
            assert_eq!(paste().expect("override never fails"), "hello \u{1f336}");
        });
    }

    /// The override unwinds even on panic (RAII), so one test can't leak clipboard
    /// state into the next — the reason `with_clipboard_override` is shaped this
    /// way too.
    #[test]
    fn paste_override_unwinds_after_the_body() {
        with_paste_override("x", || {});
        // Outside the override the real helper runs; we only assert the override
        // is gone, not what the host clipboard holds (that's the user's).
        assert!(
            PASTE_STUB
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_none()
        );
    }

    /// A clipboard helper that never answers must be given up on, not waited out.
    ///
    /// `xclip -o` blocks until the selection owner transfers; a wedged owner, a
    /// stalled compositor, or a hung macOS pasteboard server means it never does.
    /// The read has no business outliving the user's patience regardless of which
    /// thread it runs on.
    #[cfg(unix)]
    #[test]
    fn a_wedged_paste_helper_gives_up_instead_of_waiting_forever() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().expect("tempdir");
        let stub = tmp.path().join("stub-wedged.sh");
        // Never writes, never exits — the shape of a helper waiting on a
        // selection transfer that will not come.
        crate::fork_lock::write_file(&stub, "#!/bin/sh\nsleep 30\n").expect("write stub");
        let mut perms = fs::metadata(&stub).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&stub, perms).unwrap();

        let start = Instant::now();
        let err = retry_text_busy(|| capture(&stub.display().to_string(), &[]))
            .expect_err("a helper that never answers must surface an error");
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the read waited {:?} on a wedged helper",
            start.elapsed()
        );
        assert_eq!(err.kind(), io::ErrorKind::TimedOut, "got {err:?}");
    }

    #[cfg(unix)]
    #[test]
    fn copy_via_override_writes_to_stub() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().expect("tempdir");
        let stub = tmp.path().join("stub-clip.sh");
        let sidecar = tmp.path().join("captured.txt");
        crate::fork_lock::write_file(&stub, format!("#!/bin/sh\ncat > {}\n", sidecar.display()))
            .expect("write stub");
        let mut perms = fs::metadata(&stub).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&stub, perms).unwrap();

        retry_text_busy(|| with_clipboard_override(&stub, || copy_alone("hello world\n")))
            .expect("copy via stub should succeed");
        let captured = fs::read_to_string(&sidecar).expect("read sidecar");
        assert_eq!(captured, "hello world\n");
    }

    #[test]
    fn a_copy_returns_not_found_for_missing_binary() {
        let err = user_command_alone("this-binary-does-not-exist-spyc-test", "ignored")
            .expect_err("missing binary should error");
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[cfg(unix)]
    #[test]
    fn copy_via_override_propagates_non_zero_exit() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().expect("tempdir");
        let stub = tmp.path().join("stub-fail.sh");
        // Drain stdin so spyc's `write_all` doesn't fail with EPIPE
        // before the helper exits — we want to exercise the
        // *exit-status* path, not the stdin-broken-pipe path.
        crate::fork_lock::write_file(&stub, "#!/bin/sh\ncat > /dev/null\nexit 1\n")
            .expect("write stub");
        let mut perms = fs::metadata(&stub).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&stub, perms).unwrap();

        let err = retry_text_busy(|| with_clipboard_override(&stub, || copy_alone("ignored")))
            .expect_err("non-zero exit should surface as error");
        // Crucially NOT NotFound — the Linux cascade falls through
        // only on NotFound, so a present-but-failing helper must
        // produce a different ErrorKind to halt the cascade.
        assert_ne!(err.kind(), io::ErrorKind::NotFound);
        assert!(
            err.to_string().contains("exited unsuccessfully"),
            "error message should mention non-zero exit, got: {err}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn copy_reaps_child_and_errors_when_helper_ignores_large_stdin() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().expect("tempdir");
        let stub = tmp.path().join("stub-ignore.sh");
        // Helper exits 0 WITHOUT reading stdin. A payload larger than the pipe
        // buffer then overflows, and our `write_all` hits EPIPE once the reader
        // is gone. The fix must still reap the child (no zombie), must not hang,
        // and must surface the write failure rather than flash a false "yanked".
        crate::fork_lock::write_file(&stub, "#!/bin/sh\nexit 0\n").expect("write stub");
        let mut perms = fs::metadata(&stub).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&stub, perms).unwrap();

        let big = "x".repeat(512 * 1024); // >> any pipe buffer
        let err = retry_text_busy(|| with_clipboard_override(&stub, || copy_alone(&big)))
            .expect_err("a helper that ignores a large stdin should surface a write error");
        assert_eq!(err.kind(), io::ErrorKind::BrokenPipe, "got {err:?}");
    }

    /// All three precedence cases live in ONE test and run in a fixed order,
    /// on the one test thread whose `envset` overlay they set.
    #[test]
    fn resolve_override_prefers_env_over_config_over_none() {
        assert_eq!(resolve_override(None), None, "nothing set");
        assert_eq!(
            resolve_override(Some("cmd-from-config")),
            Some("cmd-from-config".to_string()),
            "config used when env absent"
        );
        assert_eq!(
            resolve_override(Some("")),
            None,
            "an empty config value doesn't count as set"
        );

        crate::envset::set("SPYC_CLIPBOARD", "cmd-from-env");
        assert_eq!(
            resolve_override(Some("cmd-from-config")),
            Some("cmd-from-env".to_string()),
            "env wins over config"
        );
        assert_eq!(
            resolve_override(None),
            Some("cmd-from-env".to_string()),
            "env alone is enough"
        );

        // An empty env override doesn't shadow a real config value — same
        // "filtered non-empty" rule applies to both sources.
        crate::envset::set("SPYC_CLIPBOARD", "");
        assert_eq!(
            resolve_override(Some("cmd-from-config")),
            Some("cmd-from-config".to_string()),
            "empty env falls through to config"
        );
    }

    /// A `[clipboard] command` that runs `stub` through `/bin/sh` rather than
    /// executing it, which rules out the `Text file busy` race
    /// [`retry_text_busy`] exists for.
    #[cfg(unix)]
    fn user_command_via_sh(stub: &std::path::Path) -> String {
        format!("/bin/sh {}", stub.display())
    }

    #[cfg(unix)]
    #[test]
    fn copy_via_user_command_splits_on_whitespace_and_args_reach_the_child() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let stub = tmp.path().join("stub-args.sh");
        let sidecar = tmp.path().join("captured.txt");
        // Echo argv (not stdin) so the test can see the split actually
        // happened, then drain stdin so the caller's write doesn't EPIPE.
        fs::write(
            &stub,
            format!("echo \"$1|$2\" > {}\ncat > /dev/null\n", sidecar.display()),
        )
        .expect("write stub");

        // The command names `/bin/sh` and the stub is its first argument: see
        // `user_command_via_sh`.
        let cmd = format!("{} first second", user_command_via_sh(&stub));
        user_command_alone(&cmd, "hello").expect("stub should succeed");
        let captured = fs::read_to_string(&sidecar).expect("read sidecar");
        assert_eq!(captured.trim(), "first|second");
    }

    #[cfg(unix)]
    #[test]
    fn copy_via_user_command_pipes_text_to_stdin() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let stub = tmp.path().join("stub-stdin.sh");
        let sidecar = tmp.path().join("captured.txt");
        fs::write(&stub, format!("cat > {}\n", sidecar.display())).expect("write stub");

        user_command_alone(&user_command_via_sh(&stub), "hello world\n")
            .expect("stub should succeed");
        let captured = fs::read_to_string(&sidecar).expect("read sidecar");
        assert_eq!(captured, "hello world\n");
    }

    #[cfg(unix)]
    #[test]
    fn copy_via_user_command_propagates_non_zero_exit() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let stub = tmp.path().join("stub-user-fail.sh");
        fs::write(&stub, "cat > /dev/null\nexit 1\n").expect("write stub");

        let err = user_command_alone(&user_command_via_sh(&stub), "ignored")
            .expect_err("non-zero exit should surface as error");
        assert!(
            err.to_string().contains("exited unsuccessfully"),
            "got: {err}"
        );
    }
}

#[cfg(test)]
mod osc52_tests {
    use super::{OSC52_MAX_BASE64, osc52_sequence};

    #[test]
    fn plain_sequence_is_osc52_clipboard_base64_bel() {
        let seq = osc52_sequence("hi", false).expect("small payload");
        // "hi" -> aGk=
        assert_eq!(seq, "\x1b]52;c;aGk=\x07");
    }

    /// Inside tmux the sequence must be DCS-wrapped with inner ESCs doubled, or tmux
    /// consumes it instead of forwarding to the outer terminal.
    #[test]
    fn tmux_wraps_in_dcs_passthrough_with_doubled_escapes() {
        let seq = osc52_sequence("hi", true).expect("small payload");
        assert!(seq.starts_with("\x1bPtmux;"), "got {seq:?}");
        assert!(seq.ends_with("\x1b\\"), "got {seq:?}");
        assert!(
            seq.contains("\x1b\x1b]52;c;aGk="),
            "inner ESC must be doubled: {seq:?}"
        );
    }

    /// **Encoding is the escaping.** Text containing the OSC terminators — the
    /// injection vector that forces `notifications::osc9_sequence` to strip control
    /// chars — cannot break out here, because everything between `52;c;` and the
    /// terminator is base64 and its alphabet excludes ESC and BEL.
    #[test]
    fn control_chars_in_the_text_cannot_terminate_the_sequence() {
        let hostile = "\x1b]52;c;evil\x07 and \x1b\\ more";
        let seq = osc52_sequence(hostile, false).expect("small payload");
        let body = seq
            .strip_prefix("\x1b]52;c;")
            .and_then(|r| r.strip_suffix('\x07'))
            .expect("well-formed wrapper");
        assert!(
            body.chars()
                .all(|c| c.is_ascii_alphanumeric() || "+/=".contains(c)),
            "payload must be pure base64, got {body:?}"
        );
        // Exactly one terminator: the one we wrote.
        assert_eq!(seq.matches('\x07').count(), 1);
    }

    /// Round-trips, so the terminal receives what the user selected.
    #[test]
    fn payload_decodes_back_to_the_original_text() {
        use base64::Engine as _;
        let text = "multi\nline\tselection — ünïcode 中";
        let seq = osc52_sequence(text, false).expect("small payload");
        let body = seq
            .strip_prefix("\x1b]52;c;")
            .and_then(|r| r.strip_suffix('\x07'))
            .expect("well-formed");
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(body)
            .expect("valid base64");
        assert_eq!(String::from_utf8(decoded).expect("utf8"), text);
    }

    /// Over-limit payloads must ERROR rather than be sent: several terminals
    /// silently truncate an oversized OSC 52, and half a selection on the clipboard
    /// is worse than a reported failure the user can act on.
    #[test]
    fn an_oversized_payload_is_refused_not_truncated() {
        // 3 bytes -> 4 base64 chars, so this comfortably exceeds the cap.
        let big = "x".repeat(OSC52_MAX_BASE64);
        let err = osc52_sequence(&big, false).expect_err("must refuse");
        assert!(err.contains("too large"), "got {err:?}");
    }

    /// And a payload just under the cap still goes out — the guard must not be so
    /// conservative that ordinary selections start failing.
    #[test]
    fn a_payload_just_under_the_cap_is_sent() {
        // 3 raw bytes encode to exactly 4 base64 chars, no padding growth.
        let raw = (OSC52_MAX_BASE64 / 4) * 3;
        let text = "y".repeat(raw);
        assert!(osc52_sequence(&text, false).is_ok());
    }
}
