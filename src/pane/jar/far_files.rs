//! A remote agent tab's files on its host (#2182, slice 6): what spyc reads
//! from the far side and what it puts there, all through the host's one ssh
//! connection ([`super::remote::Link`]), never a local path.
//!
//! - An image pasted into a remote agent is pushed into the far side's
//!   `~/.cache/spyc/xfer/<id>/`, and its path there is typed into the tab
//!   in a bracketed paste. The far agent's own clipboard read finds nothing
//!   on a headless host, so spyc never leaves the paste to it.
//! - `^a g`'s gallery, `^a R`'s resume and `codex_pin` read the far
//!   transcript and the far agent homes ([`Homes`]), resolved on the far
//!   side from its own `$HOME`, `$CLAUDE_CONFIG_DIR` and `$CODEX_HOME`.
//! - The agent HUD follows the far session file with a bounded `tail -f`
//!   ([`FarTail`]), woken by what it prints and never by a clock. It ends
//!   with the tab (dropped) or the link (ssh ends), and a lost link leaves
//!   it [`TailState::Stale`], never empty.
//!
//! Every far path passes [`super::remote::word`], an allow-list: a path
//! with any other character is refused with a message, and spyc never quotes
//! one by hand. Scripts hold no single quote and no `!`, so they read the
//! same under any login shell.

use std::fmt::Debug;
use std::io::Read;
use std::net::Shutdown;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::Context;

use super::{Link, word};

/// The most of a far file read whole ([`read`]): a transcript past it is
/// refused, not cut.
pub const MAX_READ_BYTES: u64 = 64 * 1024 * 1024;
/// How much of a far session file a new [`FarTail`] reads before it
/// follows: its last 16 MiB, as a local follower's backlog is.
pub const MAX_TAIL_BYTES: u64 = 16 * 1024 * 1024;
/// The longest line a [`FarTail`] hands on; a longer one is dropped whole.
pub const MAX_LINE_BYTES: usize = 256 * 1024;
/// A small output: a path, a listing's first name, the homes.
const SMALL: u64 = 64 * 1024;

/// How spyc runs a one-line `sh` script on a host: [`Link`] through the
/// master; a test's stand-in on this machine.
pub trait Shell: Send + Sync + Debug {
    /// Run `script` there, `input` on its standard input, and give back what
    /// it printed, at most `cap` bytes; one that fails says so.
    fn sh(&self, script: &str, input: &[u8], cap: u64) -> anyhow::Result<Vec<u8>>;
    /// The command that runs `script` there, for a caller that reads its
    /// output as it comes.
    fn command(&self, script: &str) -> anyhow::Result<Command>;
}

impl Shell for Link {
    fn sh(&self, script: &str, input: &[u8], cap: u64) -> anyhow::Result<Vec<u8>> {
        self.run_capped(script, input, cap)
    }

    fn command(&self, script: &str) -> anyhow::Result<Command> {
        self.script(script)
    }
}

/// The hosts spyc has a connection to, by the name `[remote.hosts]` gives
/// them, each with how to run a script there.
static CONNECTED: Mutex<Vec<(String, Arc<dyn Shell>)>> = Mutex::new(Vec::new());

/// How spyc reaches `host` now, when it has a connection to it.
pub fn connected(host: &str) -> Option<Arc<dyn Shell>> {
    CONNECTED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .find(|(name, _)| name == host)
        .map(|(_, shell)| Arc::clone(shell))
}

/// `host` is connected through `shell`, in place of any earlier connection.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "a host's ssh master (`Hosts::connected`, `Master::link`) registers its link: slice 1 of #2182"
    )
)]
pub fn set_connected(host: &str, shell: Arc<dyn Shell>) {
    let mut hosts = CONNECTED.lock().unwrap_or_else(PoisonError::into_inner);
    hosts.retain(|(name, _)| name != host);
    hosts.push((host.to_string(), shell));
}

/// `host`'s connection has gone.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "a host's ssh master says when it ends: slice 1 of #2182"
    )
)]
pub fn forget(host: &str) {
    CONNECTED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|(name, _)| name != host);
}

/// A name inside a far directory: a [`word`] with no `/`, not hidden.
fn file_name(name: &str) -> anyhow::Result<&str> {
    let name = word(name)?;
    anyhow::ensure!(
        !name.contains('/') && !name.starts_with('.'),
        "a far file name spyc doesn't write: {name:?}"
    );
    Ok(name)
}

/// The far path a script printed, on its first line, as a [`word`].
fn printed_path(out: &[u8]) -> anyhow::Result<String> {
    let text = String::from_utf8_lossy(out);
    let line = text.lines().next().unwrap_or_default();
    word(line)
        .map(str::to_string)
        .context("the far side named a path spyc won't type")
}

/// Put `bytes` there as `name` in `~/.cache/spyc/xfer/<id>/`, and give back
/// its path there. Written to a temporary name, its size checked, then
/// renamed: a cut-off push leaves no file of that name, and its temporary
/// file is removed. The directory is `0700`, the file `0600`.
pub fn push(far: &dyn Shell, id: &str, name: &str, bytes: &[u8]) -> anyhow::Result<String> {
    let (id, name) = (file_name(id)?, file_name(name)?);
    let len = bytes.len();
    let script = format!(
        "umask 077 && d=\"$HOME\"/.cache/spyc/xfer/{id} && mkdir -p \"$d\" && \
         t=\"$d\"/.incoming.$$ && if cat > \"$t\" && test $(($(wc -c < \"$t\"))) -eq {len} \
         && mv -f \"$t\" \"$d\"/{name}; then printf \"%s\\n\" \"$d\"/{name}; \
         else rm -f \"$t\"; exit 1; fi"
    );
    let out = far
        .sh(&script, bytes, SMALL)
        .with_context(|| format!("push {name} into the far xfer directory"))?;
    printed_path(&out)
}

/// The far file at `path`, whole: one past `cap` bytes is refused.
pub fn read(far: &dyn Shell, path: &str, cap: u64) -> anyhow::Result<Vec<u8>> {
    let path = word(path)?;
    let over = cap.saturating_add(1);
    let bytes = far
        .sh(&format!("exec head -c {over} {path}"), b"", over)
        .with_context(|| format!("read {path} there"))?;
    anyhow::ensure!(
        (bytes.len() as u64) <= cap,
        "{path} there is larger than {cap} bytes"
    );
    Ok(bytes)
}

/// The far side's homes, resolved there: its `$HOME`; Claude Code's,
/// `$CLAUDE_CONFIG_DIR` else `~/.claude`; codex's, `$CODEX_HOME` else
/// `~/.codex`. Only an absolute value names a home.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Homes {
    pub home: String,
    pub claude: String,
    pub codex: String,
}

/// What a far `printf` of the three variables says, as [`Homes`].
pub fn parse_homes(out: &str) -> anyhow::Result<Homes> {
    let mut values = [None, None, None];
    for line in out.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let slot = match key {
            "home" => 0,
            "claude" => 1,
            "codex" => 2,
            _ => continue,
        };
        anyhow::ensure!(values[slot].is_none(), "the far side said {key} twice");
        values[slot] = Some(value.to_string());
    }
    let [Some(home), Some(claude), Some(codex)] = values else {
        anyhow::bail!("the far side didn't say its homes: {out:?}");
    };
    anyhow::ensure!(
        home.starts_with('/'),
        "the far HOME isn't absolute: {home:?}"
    );
    word(&home).context("the far HOME")?;
    let or_under = |value: String, dir: &str| -> anyhow::Result<String> {
        let path = if value.starts_with('/') {
            value
        } else {
            format!("{}/{dir}", home.trim_end_matches('/'))
        };
        word(&path)?;
        Ok(path)
    };
    Ok(Homes {
        claude: or_under(claude, ".claude")?,
        codex: or_under(codex, ".codex")?,
        home,
    })
}

/// The far side's [`Homes`], in one round trip.
pub fn homes(far: &dyn Shell) -> anyhow::Result<Homes> {
    let out = far
        .sh(
            "printf \"home=%s\\nclaude=%s\\ncodex=%s\\n\" \"$HOME\" \"$CLAUDE_CONFIG_DIR\" \"$CODEX_HOME\"",
            b"",
            SMALL,
        )
        .context("ask the far side its homes")?;
    parse_homes(&String::from_utf8_lossy(&out))
}

/// The newest file in the far directory `dir` whose name ends `suffix`, by
/// its time written; `None` when there is none, or no such directory. A
/// name that isn't a [`word`] is passed over.
pub fn newest(far: &dyn Shell, dir: &str, suffix: &str) -> anyhow::Result<Option<String>> {
    let dir = word(dir)?.trim_end_matches('/');
    let suffix = word(suffix)?;
    let out = far
        .sh(
            &format!("cd {dir} 2>/dev/null || exit 0; exec ls -1t"),
            b"",
            MAX_LISTING,
        )
        .with_context(|| format!("list {dir} there"))?;
    Ok(String::from_utf8_lossy(&out)
        .lines()
        .find(|name| name.ends_with(suffix) && file_name(name).is_ok())
        .map(|name| format!("{dir}/{name}")))
}

/// The most of a far listing read.
const MAX_LISTING: u64 = 4 * 1024 * 1024;

/// The far Claude Code transcript of a tab in `cwd`: its pinned session's
/// when it has one, else the newest in its project's directory.
pub fn claude_transcript(
    far: &dyn Shell,
    claude_home: &str,
    cwd: &str,
    session: Option<&str>,
) -> anyhow::Result<Option<String>> {
    let dir = format!(
        "{}/projects/{}",
        claude_home.trim_end_matches('/'),
        crate::state::sessions::project_slug(std::path::Path::new(cwd))
    );
    match session {
        Some(id) => Ok(Some(format!("{}/{}.jsonl", word(&dir)?, file_name(id)?))),
        None => newest(far, &dir, ".jsonl"),
    }
}

/// The far Claude Code transcript of `session`, in whichever project's
/// directory under `claude_home` holds it: one, or none when there is none
/// or more than one (never a guess).
pub fn session_transcript(
    far: &dyn Shell,
    claude_home: &str,
    session: &str,
) -> anyhow::Result<Option<String>> {
    let home = word(claude_home)?.trim_end_matches('/');
    let session = file_name(session)?;
    let out = far
        .sh(
            &format!(
                "for f in {home}/projects/*/{session}.jsonl; do \
                 test -f \"$f\" && printf \"%s\\n\" \"$f\"; done; exit 0"
            ),
            b"",
            SMALL,
        )
        .with_context(|| format!("look for session {session} there"))?;
    let text = String::from_utf8_lossy(&out);
    let mut found = text.lines().filter(|line| word(line).is_ok());
    Ok(match (found.next(), found.next()) {
        (Some(one), None) => Some(one.to_string()),
        _ => None,
    })
}

/// `path` as the tab receives it: in a bracketed paste when its program
/// asked for one, as Claude Code takes an image's path; as typed otherwise.
pub fn typed_path(path: &str, bracketed: bool) -> anyhow::Result<Vec<u8>> {
    let path = word(path)?;
    let mut bytes = Vec::with_capacity(path.len() + 12);
    if bracketed {
        bytes.extend_from_slice(b"\x1b[200~");
    }
    bytes.extend_from_slice(path.as_bytes());
    if bracketed {
        bytes.extend_from_slice(b"\x1b[201~");
    }
    Ok(bytes)
}

/// How a far follower stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TailState {
    /// It reads what the far file gains.
    Following,
    /// Its link ended under it: what it showed is kept, marked stale, with
    /// what ssh said.
    Stale(String),
    /// Its tab let it go.
    Ended,
}

/// A bounded `tail -f` of one far file through the host's connection. The
/// far side prints where it started, then the file's last
/// [`MAX_TAIL_BYTES`] and whatever it gains; a reader thread splits it into
/// lines and wakes its owner after each read. Nothing reads on a clock.
///
/// SPYC-TRAP(far-tail-ends-with-its-link): ssh's end is the follower's
/// end, and the far `tail` ends with its session (its standard input closes,
/// and the script kills it): a follower left running on either side reads
/// for a tab that has gone.
pub struct FarTail {
    /// The reader's end of ssh's output, shut down as the follower ends.
    stop: UnixStream,
    child: Arc<Mutex<Option<Child>>>,
    state: Arc<Mutex<TailState>>,
    offset: Arc<AtomicU64>,
    closed: Arc<AtomicBool>,
}

impl Debug for FarTail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FarTail")
            .field("state", &self.state())
            .field("offset", &self.offset())
            .finish_non_exhaustive()
    }
}

/// The far script a [`FarTail`] runs for `path`: it prints where it starts,
/// then becomes the `tail` (so its pid is the follower's), and a watcher
/// beside it, holding nothing of its output, ends it once its standard input
/// closes, as it does when the session ends.
fn tail_script(path: &str) -> String {
    format!(
        "test -f {path} || {{ echo no file {path} >&2; exit 3; }}; \
         s=$(($(wc -c < {path}))); n=$((s > {MAX_TAIL_BYTES} ? s - {MAX_TAIL_BYTES} + 1 : 1)); \
         echo $n; exec 3<&0; {{ cat <&3; kill $$; }} >/dev/null 2>&1 & \
         exec tail -c +$n -f {path} 0</dev/null 3<&-"
    )
}

impl FarTail {
    /// Follow the far file at `path`: each complete line, newline included,
    /// to `line`, then `wake`. A first line cut by the backlog's bound is
    /// dropped, and so is a line past [`MAX_LINE_BYTES`].
    pub fn follow(
        far: &dyn Shell,
        path: &str,
        line: impl FnMut(&[u8]) + Send + 'static,
        wake: impl Fn() + Send + 'static,
    ) -> anyhow::Result<Self> {
        let path = word(path)?;
        let mut command = far.command(&tail_script(path))?;
        let (mut err, err_theirs) = crate::child_io::output().context("ssh's errors")?;
        // A socketpair, not a pipe: the reader waits for its end, and the
        // follower's `shutdown` reaches it whoever else holds a copy.
        let (out, theirs) = UnixStream::pair().context("the follower's output")?;
        let stop = out.try_clone().context("the follower's output")?;
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::from(OwnedFd::from(theirs)))
            .stderr(err_theirs);
        let child = crate::fork_lock::forking(|| command.spawn())
            .with_context(|| format!("follow {path} there"))?;
        drop(command);
        let tail = Self {
            stop,
            child: Arc::new(Mutex::new(Some(child))),
            state: Arc::new(Mutex::new(TailState::Following)),
            offset: Arc::new(AtomicU64::new(0)),
            closed: Arc::new(AtomicBool::new(false)),
        };
        let reader = Reader {
            child: Arc::clone(&tail.child),
            state: Arc::clone(&tail.state),
            offset: Arc::clone(&tail.offset),
            closed: Arc::clone(&tail.closed),
        };
        std::thread::Builder::new()
            .name("far-tail".into())
            .spawn(move || reader.run(out, &mut err, line, wake))
            .context("start the far follower's reader")?;
        Ok(tail)
    }

    /// How it stands.
    pub fn state(&self) -> TailState {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Where in the far file the next byte read comes from.
    pub fn offset(&self) -> u64 {
        self.offset.load(Ordering::Acquire)
    }
}

impl Drop for FarTail {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Release);
        let _ = self.stop.shutdown(Shutdown::Both);
        let child = self
            .child
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(mut child) = child {
            drop(child.stdin.take());
            let _ = child.kill();
            let _ = child.wait();
        }
        *self.state.lock().unwrap_or_else(PoisonError::into_inner) = TailState::Ended;
    }
}

/// The reader thread's half of a [`FarTail`].
struct Reader {
    child: Arc<Mutex<Option<Child>>>,
    state: Arc<Mutex<TailState>>,
    offset: Arc<AtomicU64>,
    closed: Arc<AtomicBool>,
}

impl Reader {
    fn run(
        self,
        mut out: impl Read,
        err: &mut std::fs::File,
        mut line: impl FnMut(&[u8]),
        wake: impl Fn(),
    ) {
        let mut lines = Lines::default();
        let mut chunk = vec![0; 64 * 1024];
        loop {
            match out.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let gained = lines.feed(&chunk[..n], &mut line);
                    if let Some(start) = lines.start.take() {
                        self.offset.store(start, Ordering::Release);
                    }
                    self.offset.fetch_add(gained, Ordering::AcqRel);
                    wake();
                }
            }
        }
        let child = self
            .child
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(mut child) = child {
            let _ = child.wait();
        }
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        let said = crate::child_io::written(err, SMALL).unwrap_or_default();
        let said = String::from_utf8_lossy(&said);
        let why = said
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("the link ended")
            .trim()
            .to_string();
        *self.state.lock().unwrap_or_else(PoisonError::into_inner) = TailState::Stale(why);
        wake();
    }
}

/// Splits a far follower's bytes: its first line is where it started (a
/// 1-based offset); then lines of the file.
#[derive(Default)]
struct Lines {
    header: Vec<u8>,
    header_done: bool,
    start: Option<u64>,
    pending: Vec<u8>,
    discarding: bool,
}

impl Lines {
    /// Feed `bytes`; give back how many bytes of the file they held.
    fn feed(&mut self, mut bytes: &[u8], line: &mut impl FnMut(&[u8])) -> u64 {
        if !self.header_done {
            let Some(end) = bytes.iter().position(|b| *b == b'\n') else {
                self.header.extend_from_slice(bytes);
                return 0;
            };
            self.header.extend_from_slice(&bytes[..end]);
            bytes = &bytes[end + 1..];
            self.header_done = true;
            let first: u64 = String::from_utf8_lossy(&self.header)
                .trim()
                .parse()
                .unwrap_or(1);
            self.start = Some(first.saturating_sub(1));
            // Started inside the file: its first line is cut.
            self.discarding = first > 1;
        }
        for fragment in bytes.split_inclusive(|b| *b == b'\n') {
            let complete = fragment.last() == Some(&b'\n');
            if !self.discarding {
                if self.pending.len().saturating_add(fragment.len()) > MAX_LINE_BYTES {
                    self.pending.clear();
                    self.discarding = true;
                } else {
                    self.pending.extend_from_slice(fragment);
                }
            }
            if complete {
                if !self.discarding {
                    line(&self.pending);
                }
                self.pending.clear();
                self.discarding = false;
            }
        }
        bytes.len() as u64
    }
}

#[cfg(test)]
#[path = "far_files_here.rs"]
pub mod here;

#[cfg(test)]
#[path = "far_files_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "far_files_ssh_tests.rs"]
mod ssh_tests;
