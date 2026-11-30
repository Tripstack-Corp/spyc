//! Pty subprocess host shared by `Pane` and `BackgroundTask`.
//!
//! Both wrap the same kernel: spawn a pty, run a reader thread that
//! pumps bytes into a channel, expose a writer for the user side, hold
//! the master so we can resize and the child so we can reap. Pre-v1.5
//! that machinery was duplicated across `pane::Pane::spawn_with_env`
//! and `app::spawn_capture`; v1.5 Phase 6 hoists it here so both
//! consumers reduce to a thin wrapper plus their own state (terminal
//! engine for `Pane`, flat byte buffer + lifecycle metadata for
//! `BackgroundTask`).
//!
//! Input delivery runs on a bounded worker queue: a stopped or non-reading
//! child may stall its writer, never the application event loop.
//!
//! A pane tab's program may run in a jar instead (`super::jar`), whose
//! stand-ins for the master and the child take the place of the PTY's. Every
//! signal to a jarred program then goes through its jar, never to a pid
//! (finding 10).

use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;

use portable_pty::{MasterPty, PtySize};
use spyc_jar::proto::JarSignal;

use super::PaneWake;

mod input_writer;
mod jarred;
use input_writer::InputWriter;
pub use input_writer::MAX_BYTES as MAX_INPUT_BYTES;
pub use input_writer::{NOT_SENT, ReplyWriter};

/// How long [`PtyHost::reap_exit`] polls for a cleanly-exiting child after
/// EOF before it concludes the child is the EOF-but-alive case and SIGKILLs
/// the group. Short enough that a pathological detached child stalls the
/// main loop only briefly (once), long enough to cover the normal
/// "try_wait raced the exit" window without killing a child that was about
/// to exit on its own.
const REAP_GRACE: std::time::Duration = std::time::Duration::from_millis(200);

/// Bound on the reader→consumer channel, in 8 KiB read chunks. A full channel
/// blocks the reader thread's `send`, which lets the pty's kernel buffer fill
/// and the child's `write` throttle — natural terminal flow control — so a
/// firehose child (`yes`, `cat /dev/urandom`) can't grow the channel without
/// limit when the consumer (the terminal engine for a `Pane`, the per-tick `drain`
/// for a capture/task) falls behind. 512 ⇒ ≤4 MiB buffered: far above any
/// legitimate interactive burst (a full-screen redraw is a few chunks), small
/// enough that the parser catches up quickly once a firehose is interrupted.
/// Safe because every container drains continuously (parser worker / per-tick
/// drain) and teardown drops the receiver, so a blocked `send` is transient
/// backpressure that always resolves — never a wedge.
const READER_CHANNEL_CAP: usize = 512;

/// MVU Phase 3b/3c: the wake half of a pty consumer — a lost-wakeup-safe
/// edge flag plus the closure fired on its 0→1 transition. Used by Pane's
/// parser worker (3b, via `adopt`) AND, in 3c, by the `PtyHost` reader
/// thread for main-loop-drained captures/tasks (installed at runtime via
/// [`PtyHost::set_wake`], so a `take_host`-reclaimed reader can be
/// re-targeted). `fire` is type-erased (`Arc<dyn Fn()>`), so no `Message`
/// leaks into the kernel — the `app → pane` layering stays one-directional.
#[derive(Clone)]
pub struct Wake {
    pub pending: Arc<AtomicBool>,
    pub fire: PaneWake,
}

/// Reader-thread → main-loop event. One message per chunk of pty
/// bytes, then exactly one `Closed` when the master sees EOF.
pub enum PtyEvent {
    Bytes(Vec<u8>),
    Closed,
}

/// Configuration for spawning a pty subprocess.
///
/// The fields cover everything that varied between
/// `Pane::spawn_with_env` (TERM=xterm-256color, resize-nudge,
/// SPYC_CONTEXT env) and `spawn_capture` (TERM=dumb, FORCE_COLOR,
/// PAGER=cat, no resize-nudge needed because captures aren't
/// interactive). Callers fill in only the fields that matter for
/// their use case.
pub struct PtySpec<'a> {
    pub command: &'a str,
    pub rows: u16,
    pub cols: u16,
    pub cwd: &'a Path,
    /// Env vars that override / extend the inherited env. Caller-
    /// supplied entries win over the defaults `PtyHost::spawn` sets
    /// (TERM, COLUMNS, LINES, plus any caller `extra_env`).
    pub env: &'a [(&'a str, &'a str)],
    /// The project's `:setenv` variables, under every other entry.
    pub project_env: &'a [(String, String)],
    /// Set as the child's `TERM`. `xterm-256color` for interactive
    /// panes, `dumb` for `!` captures.
    pub term: &'a str,
    /// Whether to send a SIGWINCH-equivalent resize after spawn so
    /// rc-file shells (p10k / oh-my-zsh) re-query the pty geometry.
    /// `Pane::spawn_with_env` did this; `spawn_capture` did not.
    pub nudge_winch: bool,
    /// True if `SPYC_PTY_DEBUG` was set in the spyc environment at
    /// startup. Cached at spawn so the per-tick drain doesn't pay a
    /// `std::env::var` lookup. `Pane` sets this; capture does not.
    pub debug_dump: bool,
    /// Wrap the command as `exec <command>` inside the shell so the shell
    /// sources the user's rc (PATH/aliases) and then **replaces itself** with
    /// the command — no wrapper-shell process survives. Set for interactive
    /// **panes** so a long-running agent IS the pty's direct child / session
    /// leader: `^z` suspend (`SIGSTOP`) then works without an interactive
    /// job-control shell reclaiming the tty and tearing the agent down on
    /// resume. NOT set for `!` captures / background tasks — `exec` would drop
    /// the tail of a compound command (`a && b`). No-op for an empty command.
    pub exec_replace: bool,
    /// Record home variables after shell rc loading, before the command execs.
    pub capture_launch_env: bool,
    /// Run the program in a jar, when one can be started.
    pub jar: Option<super::jar::Spec>,
    /// The jar this start's record names (a restored tab's, or the one a
    /// restart replaces): a program it may still hold is never started on a
    /// PTY of spyc's beside it.
    pub record: Option<&'a Path>,
    /// That jar as a process, when the record names it (R4-1).
    pub record_process: Option<super::jar::JarProcess>,
}

pub use super::launch_env::LaunchEnvironment;

/// Shared pty host: master + writer + child + reader thread + drain
/// channel, plus the small bag of state every consumer needs
/// (last_size, closed, exit_status, debug_dump).
///
/// Owned by `Pane` (which adds a terminal engine on top) and by
/// `BackgroundTask` (which adds a flat byte buffer + lifecycle
/// metadata). Same fields, same semantics — only the shell
/// differs.
pub struct PtyHost {
    launch_env: Option<super::launch_env::RecordFile>,
    /// The jar the program runs in, which sends it every signal.
    jar: Option<super::jar::Signals>,
    /// Where a jarred pane's snapshots go.
    snapshots: Option<super::jar::SnapshotSink>,
    /// The jar's socket, which a saved session records.
    jar_socket: Option<std::path::PathBuf>,
    /// That jar as a process, and whether it couldn't be reached (R4-1).
    pub jar_facts: super::jar::JarFacts,
    /// A program taken back from its jar, until the pane takes its snapshot.
    adoption: Option<super::jar::Adoption>,
    adopted: bool,
    pub master: Box<dyn MasterPty + Send>,
    input: InputWriter,
    pub child: Box<dyn portable_pty::Child + Send + Sync>,
    /// Receiver for the reader thread's byte chunks. `None` after
    /// `take_event_rx()` — consumers (e.g. `Pane` with the v1.50.84
    /// parser worker) that want to drain on a separate thread move
    /// the receiver out at construction. Consumers that drain on
    /// the main thread (`PendingCapture`, `BackgroundTask`) leave
    /// the receiver in place and call [`Self::drain`].
    pub event_rx: Option<mpsc::Receiver<PtyEvent>>,
    /// Set by the reader thread when it sees EOF — exposes the
    /// closed state to whichever thread holds the parser. `closed`
    /// (below) is the main-thread-only mirror that also tracks
    /// whether we've harvested `exit_status` yet.
    pub closed_atomic: Arc<AtomicBool>,
    pub closed: bool,
    pub exit_status: Option<portable_pty::ExitStatus>,
    pub last_size: (u16, u16),
    pub debug_dump: bool,
    /// Set by the reader once it has read anything the program wrote.
    wrote: Arc<AtomicBool>,
    /// MVU Phase 3c: runtime-swappable wake slot the reader thread
    /// re-loads each iteration. `None` for a `Pane` (its parser worker
    /// wakes via its own `Wake`); `Some` for a main-loop-drained capture/
    /// task, installed via [`Self::set_wake`]. A slot (not a spawn-time
    /// closure) is required because `demote_pane_to_task` reclaims a host
    /// whose reader is already blocked in `read()` — only a slot can
    /// retro-target it. Cleared (`clear_wake_slot`) on promote / hard-kill
    /// so a teardown-racing close-wake fires through `None`.
    wake: Arc<Mutex<Option<Wake>>>,
}

/// Result of a single drain pass: whether this drain observed the
/// EOF that closes the host. Pre-v1.50.84 also carried a `had_bytes`
/// flag for the now-removed main-thread Pane-parsing path; the
/// remaining consumers (`PendingCapture`, `BackgroundTask`) only
/// care about the close transition.
pub struct DrainResult {
    /// True when the reader thread's `Closed` event arrived during
    /// *this* drain. `closed` on the host is sticky (stays true
    /// across subsequent drains); `newly_closed` is only true the
    /// frame we transitioned.
    pub newly_closed: bool,
}

/// MVU Phase 5 PR8: the digested outcome of a bounded exit reap
/// ([`PtyHost::reap_exit`]). Carries the few facts the capture/task
/// finalizers need to reproduce their exact status strings.
#[derive(Debug)]
pub enum ExitOutcome {
    /// The child was reaped with a status. `code` is `exit_code()`;
    /// `success` is `status.success()` (NOT `code == 0` — portable_pty
    /// maps signal deaths to `success() == false`). Captures hardcode
    /// `"exit 0"` on `success`.
    Exited { code: u32, success: bool },
    /// A signal killed the program: what that reads as
    /// ([`super::ending::killed_words`]), never an exit code.
    Killed(String),
    /// `wait()` returned `Err` — only the task path renders this
    /// (`"error: {msg}"` → `TaskStatus::Crashed`).
    Errored(String),
}

/// MVU Phase 5 PR8: pure digest of a reaped child status into an
/// [`ExitOutcome`] — split out of [`PtyHost::reap_exit`] so the code/
/// success mapping is unit-testable without spawning a subprocess (the
/// reap itself just supplies the `try_wait`-cached status or one
/// `wait()`).
fn digest_exit(reaped: std::io::Result<portable_pty::ExitStatus>, wrote: bool) -> ExitOutcome {
    match reaped {
        Ok(status) if let Some(signal) = super::ending::killed_by(&status) => {
            ExitOutcome::Killed(super::ending::killed_words(signal, wrote))
        }
        Ok(status) => ExitOutcome::Exited {
            code: status.exit_code(),
            success: status.success(),
        },
        Err(e) => ExitOutcome::Errored(e.to_string()),
    }
}

impl PtyHost {
    /// Spawn `spec.command` in a fresh pty of `spec.rows × spec.cols`.
    /// Same machinery that `Pane::spawn_with_env` and `spawn_capture`
    /// used pre-v1.5; consumers now share it.
    pub fn spawn(spec: PtySpec) -> anyhow::Result<Self> {
        let (shell, mut shell_args) =
            crate::shell::pane_invocation(spec.command, spec.exec_replace);
        let launch_env = if spec.capture_launch_env && !spec.command.trim().is_empty() {
            Some(super::launch_env::prepare(&mut shell_args, spec.env)?)
        } else {
            None
        };
        // First, so spyc's own keys (TERM/COLUMNS/LINES/…) win on collision.
        let mut env = spec.project_env.to_vec();
        env.push(("TERM".into(), spec.term.into()));
        env.push(("COLUMNS".into(), spec.cols.to_string()));
        env.push(("LINES".into(), spec.rows.to_string()));
        env.extend(
            spec.env
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string())),
        );

        let mut argv = vec![shell];
        argv.extend(shell_args);
        // SPYC-TRAP(jar-or-nothing): a program asked for in a jar runs in one
        // or not at all; only a tab with jars off runs on a PTY of spyc's.
        let (jar, spawned) = match &spec.jar {
            Some(jar) => jar_parts(super::jar::spawn(
                jar,
                spec.command,
                &argv,
                spec.cwd,
                (spec.rows, spec.cols),
                &env,
            )?)?,
            None => (None, spawn_unless_held(&spec, &argv, &env)?),
        };
        let mut host = Self::running(spawned, (spec.rows, spec.cols), spec.debug_dump);
        if spec.jar.is_none()
            && let (Some(pid), Some(tty)) = (host.child.process_id(), host.master.tty_name())
        {
            super::native_pty::watch_start(pid, tty, Arc::clone(&host.closed_atomic));
        }
        host.launch_env = launch_env;
        if let Some(jar) = jar {
            host.set_jar(jar);
        }
        if spec.nudge_winch {
            // Send SIGWINCH so rc-file shells re-query the pty size
            // and render their first prompt at the right geometry.
            let _ = host.master.resize(PtySize {
                rows: spec.rows,
                cols: spec.cols,
                pixel_width: 0,
                pixel_height: 0,
            });
        }
        Ok(host)
    }

    /// A host around a program already running in a jar, or a stand-in's.
    pub(crate) fn around_jar(j: super::jar::Jarred, size: (u16, u16)) -> anyhow::Result<Self> {
        let (jar, spawned) = jar_parts(j)?;
        let mut host = Self::running(spawned, size, false);
        if let Some(jar) = jar {
            host.set_jar(jar);
        }
        Ok(host)
    }

    fn set_jar(&mut self, jar: JarFields) {
        self.jar = jar.signals;
        self.snapshots = jar.snapshots;
        self.jar_socket = jar.socket;
        self.jar_facts = jar.facts;
        self.adopted = jar.adoption.is_some();
        self.adoption = jar.adoption;
    }

    /// The adoption's snapshot, once: the pane's engine starts from it.
    pub const fn take_adoption(&mut self) -> Option<super::jar::Adoption> {
        self.adoption.take()
    }

    /// The host of a running program, its reader thread started.
    fn running(
        (master, reader, input, child): Spawned,
        size: (u16, u16),
        debug_dump: bool,
    ) -> Self {
        // Background thread pumps reader → channel. The render loop
        // drains the channel without blocking on child output. The channel is
        // BOUNDED (`READER_CHANNEL_CAP`): a full channel blocks the reader's
        // `send`, applying backpressure so a firehose child can't grow it
        // without limit when the consumer falls behind (see the const).
        let (tx, event_rx) = mpsc::sync_channel::<PtyEvent>(READER_CHANNEL_CAP);
        let closed_atomic = Arc::new(AtomicBool::new(false));
        let closed_flag = Arc::clone(&closed_atomic);
        // MVU Phase 3c: the wake slot the reader re-loads each iteration.
        // Starts empty; a capture/task installs its wake via `set_wake`.
        let wake: Arc<Mutex<Option<Wake>>> = Arc::new(Mutex::new(None));
        let wake_reader = Arc::clone(&wake);
        let wrote = Arc::new(AtomicBool::new(false));
        let reader = Box::new(Noting {
            reader,
            wrote: Arc::clone(&wrote),
        });
        thread::spawn(move || reader_loop(reader, &tx, &closed_flag, &wake_reader));
        Self {
            launch_env: None,
            jar: None,
            snapshots: None,
            jar_socket: None,
            jar_facts: super::jar::JarFacts::NONE,
            adoption: None,
            adopted: false,
            wake,
            master,
            input,
            child,
            event_rx: Some(event_rx),
            closed_atomic,
            closed: false,
            exit_status: None,
            last_size: size,
            debug_dump,
            wrote,
        }
    }

    /// Whether anything the program wrote was read.
    pub fn wrote(&self) -> bool {
        self.wrote.load(Ordering::Acquire)
    }

    /// The post-rc record may not have arrived when spawn returns.
    pub fn launch_environment(&self) -> Option<LaunchEnvironment> {
        LaunchEnvironment::read(self.launch_environment_path()?)
    }

    pub fn launch_environment_path(&self) -> Option<&Path> {
        self.launch_env
            .as_ref()
            .map(super::launch_env::RecordFile::path)
    }

    /// Take the byte-event receiver out of the host so a worker
    /// thread can drain it directly (Pane's parser thread, v1.50.84).
    /// After this call, [`Self::drain`] becomes a no-op — callers
    /// that move the receiver are responsible for processing bytes
    /// elsewhere.
    pub const fn take_event_rx(&mut self) -> Option<mpsc::Receiver<PtyEvent>> {
        self.event_rx.take()
    }

    /// MVU Phase 3c: install (or replace) the reader-thread wake. Called
    /// when a host enters a main-loop-drained container (capture/task) and
    /// on each `:fg`/`^Z`/demote transition — a single atomic store
    /// re-targets the already-running reader. The reader re-loads the slot
    /// per iteration, so this takes effect on the next chunk/EOF.
    pub fn set_wake(&self, w: Wake) {
        *self
            .wake
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(w);
    }

    /// MVU Phase 3c: fire the installed wake once, now. Called right after
    /// `set_wake` so any bytes the reader delivered during the install window
    /// (slot was `None`, so the reader fired nothing) get drained within one
    /// wakeup rather than waiting out the `MAX_IDLE_CAP` ceiling. No-op when
    /// no wake is set.
    pub fn fire_wake_now(&self) {
        // Clone the fire closure out and drop the guard before calling it
        // (don't hold the per-host lock across the wake's send).
        let fire = self
            .wake
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .map(|w| w.fire.clone());
        if let Some(fire) = fire {
            fire();
        }
    }

    /// MVU Phase 3c: clear the wake slot (back to `None`). Used on promote
    /// (host → Pane, which installs its own parser-worker wake) and on
    /// hard-kill, so a teardown-racing close-wake fires through `None` and
    /// never targets a container the host just left.
    pub fn clear_wake_slot(&self) {
        *self
            .wake
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }

    /// MVU Phase 3c: clear the wake edge flag (clear-before-read). The main
    /// loop calls this as the FIRST statement before `drain()` at each
    /// capture/task drain site — never inside `drain()` — so a chunk racing
    /// the clear re-arms the producer CAS and re-sends (at most one
    /// redundant wake, never a lost final chunk). No-op when no wake is set.
    pub fn clear_wake_pending(&self) {
        // Clone the flag Arc out and drop the guard before the store
        // (clippy nursery significant-drop discipline; cheap refcount bump).
        let pending = self
            .wake
            .lock()
            .expect("wake mutex poisoned")
            .as_ref()
            .map(|w| Arc::clone(&w.pending));
        if let Some(p) = pending {
            p.store(false, Ordering::Release);
        }
    }

    /// Drain all pending events, dispatching byte chunks to
    /// `on_bytes` and updating `closed` / `exit_status` when the
    /// reader thread observes EOF. Mirrors what `Pane::drain_output`
    /// did pre-refactor — extracted here so `BackgroundTask` can
    /// reuse the same lifecycle.
    pub fn drain<F: FnMut(&[u8])>(&mut self, mut on_bytes: F) -> DrainResult {
        let mut newly_closed = false;
        let Some(rx) = self.event_rx.as_ref() else {
            return DrainResult { newly_closed };
        };
        while let Ok(event) = rx.try_recv() {
            if self.debug_dump
                && let PtyEvent::Bytes(ref bytes) = event
            {
                super::append_pty_debug(bytes);
            }
            match event {
                PtyEvent::Bytes(bytes) => on_bytes(&bytes),
                PtyEvent::Closed => {
                    if !self.closed {
                        newly_closed = true;
                    }
                    self.closed = true;
                    // Non-blocking harvest — never call wait() here,
                    // it blocks the render loop. mark_exited (a
                    // helper on the consumer) can retry on
                    // subsequent ticks.
                    if let Ok(Some(status)) = self.child.try_wait() {
                        self.exit_status = Some(status);
                    }
                }
            }
        }
        DrainResult { newly_closed }
    }

    /// The loop's single, bounded exit reap. Call ONLY after a drain
    /// observed `newly_closed` (the reader saw EOF on the pty master).
    ///
    /// Fast path: return the status already harvested by the non-blocking
    /// `try_wait` in [`Self::drain`]. Otherwise the contract used to assume
    /// "EOF ⇒ the direct child has exited" and fall back to an unconditional
    /// `self.child.wait()` — but that inference is wrong: a child that
    /// redirects/closes all of its slave fds while continuing to run
    /// (`exec srv </dev/null >log 2>&1`, a server detaching its stdio in
    /// place) makes the reader see EOF while alive, and the `wait()` then
    /// freezes the **main loop** for the child's remaining lifetime (the
    /// no-op SIGINT handler means only `kill -9` recovers). So bound it:
    /// poll briefly for the common just-exited race, then SIGKILL the
    /// process group and reap — mirroring [`Self::shutdown`]'s escalation.
    /// The kill targets the pgid the start `setsid`'d (`native_pty`), so it
    /// reaches an `exec`'d server (same PID) too.
    pub fn reap_exit(&mut self) -> ExitOutcome {
        if let Some(status) = self.exit_status.take() {
            return digest_exit(Ok(status), self.wrote());
        }
        let deadline = std::time::Instant::now() + REAP_GRACE;
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => return digest_exit(Ok(status), self.wrote()),
                Ok(None) => {
                    if std::time::Instant::now() >= deadline {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(e) => return digest_exit(Err(e), self.wrote()),
            }
        }
        // Still alive past the grace — EOF did not mean exit. Force it so
        // the reap (and the main loop) can't block indefinitely.
        #[cfg(unix)]
        if self.child.process_id().is_some() {
            self.signal_group(JarSignal::Kill);
        } else {
            let _ = self.child.kill();
        }
        #[cfg(not(unix))]
        let _ = self.child.kill();
        digest_exit(self.child.wait(), self.wrote())
    }

    /// Tell the pty about a new size. Coalesces redundant calls so
    /// repeated resizes (window-drag) don't flood the kernel with
    /// SIGWINCH. Caller is responsible for resizing any emulator
    /// (the pane's engine) sitting on top.
    pub fn resize(&mut self, rows: u16, cols: u16) -> anyhow::Result<()> {
        if (rows, cols) == self.last_size {
            return Ok(());
        }
        self.last_size = (rows, cols);
        self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })?;
        Ok(())
    }

    /// A handle for the terminal's replies to the child's queries.
    pub(crate) fn reply_writer(&self) -> ReplyWriter {
        self.input.reply_writer()
    }

    /// Queue a complete input batch without waiting for the child to read.
    /// Accepted batches retain their order; a full queue rejects the whole batch.
    pub fn write_all(&mut self, bytes: &[u8]) -> anyhow::Result<()> {
        self.input.enqueue(bytes)?;
        Ok(())
    }

    /// Queue an explicitly confirmed large file pipe without copying it. A
    /// jarred program takes no more at once than its jar's inbox holds,
    /// since nothing says what it has read: a larger pipe is refused whole,
    /// none of it sent (C5).
    pub(crate) fn write_confirmed_pipe(&mut self, bytes: Vec<u8>) -> anyhow::Result<()> {
        let most = spyc_jar::limits::INBOX_CAP;
        anyhow::ensure!(
            self.jar.is_none() || bytes.len() <= most,
            "a tab whose program runs in a jar takes at most {} MiB at once, and this is {:.1} \
             MiB: nothing was sent",
            most >> 20,
            mb(bytes.len())
        );
        self.input.enqueue_confirmed_pipe(bytes)?;
        Ok(())
    }

    /// PID of the spawned child, if available. `None` after reap or
    /// if portable_pty couldn't surface one.
    pub fn process_id(&self) -> Option<u32> {
        self.child.process_id()
    }

    /// The pty's FOREGROUND process group (`tcgetpgrp` on the master), if
    /// available. This is the group the kernel would signal on a real `^z` —
    /// the *agent's* job when the pane is an interactive `zsh -i -c <agent>`
    /// wrapper, which is a DIFFERENT group than [`Self::process_id`] (the
    /// wrapper shell). Used to suspend/resume the actual agent, not the shell.
    pub fn foreground_pgrp(&self) -> Option<u32> {
        self.master
            .process_group_leader()
            .and_then(|p| u32::try_from(p).ok())
    }

    /// Signal the program's process group, led by `pid`: through its jar
    /// when it runs in one, which knows whether that pid is still its
    /// program's.
    #[cfg(unix)]
    fn signal_group(&mut self, signal: JarSignal) {
        // SPYC-TRAP(jar-signals-through-the-jar): never `pid` for a jarred
        // program; after its exit the pid may be anyone's.
        if let Some(jar) = &self.jar {
            let _ = jar.send(signal);
            return;
        }
        let _ = self.kill_own_group(local_signal(signal));
    }

    /// `kill(-pid)` for the program spyc started, its own child. A program
    /// just started may not have reached `pty_child`'s `setsid` yet and has
    /// no group of its own, so it takes the signal itself, but only while
    /// `try_wait` says spyc hasn't reaped it: a reaped pid may be anyone's
    /// (refuter round 2, R2-1).
    #[cfg(unix)]
    fn kill_own_group(&mut self, sig: rustix::process::Signal) -> anyhow::Result<()> {
        let pid = self
            .child
            .process_id()
            .ok_or_else(|| anyhow::anyhow!("no process to signal"))?;
        let rpid = i32::try_from(pid)
            .ok()
            .and_then(rustix::process::Pid::from_raw)
            .ok_or_else(|| anyhow::anyhow!("no process group {pid}"))?;
        match rustix::process::kill_process_group(rpid, sig) {
            // SPYC-TRAP(pty-child-before-setsid): unreaped, so the pid is
            // still the program's.
            Err(rustix::io::Errno::SRCH) if self.unreaped() => {
                rustix::process::kill_process(rpid, sig)
            }
            sent => sent,
        }
        .map_err(|e| anyhow::anyhow!("signal process group {pid}: {e}"))
    }

    /// Whether the program is still spyc's unreaped child. A status
    /// `try_wait` finds now is kept for the drain, which reads it there.
    #[cfg(unix)]
    fn unreaped(&mut self) -> bool {
        if self.exit_status.is_some() {
            return false;
        }
        match self.child.try_wait() {
            Ok(None) => true,
            Ok(Some(status)) => {
                self.exit_status = Some(status);
                false
            }
            Err(_) => false,
        }
    }

    /// Signal the program's process group, as `:pause`, `:resume` and a
    /// task's `^C` do: through its jar when it runs in one.
    #[cfg(unix)]
    pub fn signal(&mut self, signal: JarSignal) -> anyhow::Result<()> {
        if let Some(jar) = &self.jar {
            return Ok(jar.send(signal)?);
        }
        self.kill_own_group(local_signal(signal))
    }

    /// Signal the job in the PTY's foreground, as a capture's `^C` and `^\\`
    /// do: locally that group (`tcgetpgrp`), else the program's. A jarred
    /// program's jar is asked, and it reads the foreground group from the PTY
    /// it holds: an interrupt goes to that group, a kill to it and to the
    /// program's (`spyc_jar`'s `life::deliver`). No number the jar reported is
    /// signalled.
    #[cfg(unix)]
    pub fn signal_foreground(&mut self, signal: JarSignal) -> anyhow::Result<()> {
        if let Some(jar) = &self.jar {
            return Ok(jar.send(signal)?);
        }
        // A `tcgetpgrp` number is a group or nothing: never a process.
        match self.foreground_pgrp() {
            Some(pgrp) => kill_group_checked(pgrp, local_signal(signal)),
            None => self.kill_own_group(local_signal(signal)),
        }
    }

    /// `^z`: stop the program's job with `SIGSTOP`, or continue it. Locally
    /// that is the PTY's foreground group, the one a real `^z` signals; a
    /// jarred program's jar signals its program's group.
    #[cfg(unix)]
    pub fn suspend(&self, resume: bool) -> anyhow::Result<()> {
        if let Some(jar) = &self.jar {
            return Ok(jar.send(if resume {
                JarSignal::Continue
            } else {
                JarSignal::Stop
            })?);
        }
        let pgrp = self
            .foreground_pgrp()
            .or_else(|| self.process_id())
            .and_then(|p| rustix::process::Pid::from_raw(i32::try_from(p).ok()?))
            .ok_or_else(|| anyhow::anyhow!("no process group to signal"))?;
        let sig = if resume {
            rustix::process::Signal::CONT
        } else {
            rustix::process::Signal::STOP
        };
        rustix::process::kill_process_group(pgrp, sig)?;
        Ok(())
    }

    /// Whether the program runs in a jar.
    pub const fn jarred(&self) -> bool {
        self.jar.is_some()
    }

    /// Where a jarred pane's snapshots go.
    pub fn snapshot_sink(&self) -> Option<super::jar::SnapshotSink> {
        self.snapshots.clone()
    }

    /// Orderly shutdown: SIGTERM the child's process group, wait up
    /// to `grace` for voluntary exit, then SIGKILL the group and
    /// reap. Mirrors `Pane::shutdown` from before the refactor —
    /// the negative-pid signal reaches grandchildren too
    /// (the start calls `setsid`, so child PID == process-group
    /// leader on Unix).
    pub fn shutdown(&mut self, grace: std::time::Duration) {
        self.shutdown_reporting(grace, || {});
    }

    /// Like [`shutdown`], but invokes `on_linger` **once** if the child is
    /// still alive a short beat after SIGTERM — i.e. it's about to hold the
    /// caller for up to `grace`. `run_teardown` uses this to name which child
    /// is stalling the exit. `on_linger` never fires on a fast path
    /// (already-closed, no PID, or a child that exits promptly on SIGTERM).
    pub fn shutdown_reporting(&mut self, grace: std::time::Duration, on_linger: impl FnOnce()) {
        if self.closed {
            // Reader thread already saw EOF; harvest exit_status if
            // we haven't yet. Non-blocking.
            if self.exit_status.is_none()
                && let Ok(Some(status)) = self.child.try_wait()
            {
                self.exit_status = Some(status);
            }
            return;
        }
        if self.child.process_id().is_none() {
            // No PID. Best-effort: ask portable-pty to kill the
            // immediate child and move on.
            let _ = self.child.kill();
            self.closed = true;
            return;
        }

        #[cfg(unix)]
        self.signal_group(JarSignal::Terminate);
        let start = std::time::Instant::now();
        let deadline = start + grace;
        let mut on_linger = Some(on_linger);
        while std::time::Instant::now() < deadline {
            match self.child.try_wait() {
                Ok(Some(status)) => {
                    self.exit_status = Some(status);
                    self.closed = true;
                    return;
                }
                Ok(None) => {
                    // Still alive past the linger threshold → tell the caller
                    // once, so a slow child is named before the grace wait.
                    if start.elapsed() >= LINGER_NARRATE_AFTER
                        && let Some(notify) = on_linger.take()
                    {
                        notify();
                    }
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(_) => break,
            }
        }
        #[cfg(unix)]
        self.signal_group(JarSignal::Kill);
        if let Ok(status) = self.child.wait() {
            self.exit_status = Some(status);
        }
        self.closed = true;
    }
}

/// How long a child may linger after SIGTERM before
/// [`PtyHost::shutdown_reporting`] fires its `on_linger` hook. Above the
/// common case (well-behaved children exit within a few ms of SIGTERM) so a
/// clean exit narrates nothing, but well under the 250 ms grace so a genuine
/// staller is named with time to read it.
const LINGER_NARRATE_AFTER: std::time::Duration = std::time::Duration::from_millis(50);

impl Drop for PtyHost {
    fn drop(&mut self) {
        if self.closed {
            return;
        }
        if self.child.process_id().is_some() {
            #[cfg(unix)]
            self.signal_group(JarSignal::Kill);
        } else {
            let _ = self.child.kill();
        }
        // Non-blocking reap; kernel handles it if already gone.
        let _ = self.child.try_wait();
    }
}

/// `bytes` in MiB, for a message.
#[cfg(unix)]
#[allow(clippy::cast_precision_loss)]
fn mb(bytes: usize) -> f64 {
    bytes as f64 / f64::from(1u32 << 20)
}

/// `kill(-pgrp, sig)`: the process group `pgrp` leads, and nothing else. A
/// number with no group is an error, never signalled as a process.
#[cfg(unix)]
fn kill_group_checked(pgrp: u32, sig: rustix::process::Signal) -> anyhow::Result<()> {
    let rpid = i32::try_from(pgrp)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
        .ok_or_else(|| anyhow::anyhow!("no process group {pgrp}"))?;
    rustix::process::kill_process_group(rpid, sig)
        .map_err(|e| anyhow::anyhow!("signal process group {pgrp}: {e}"))
}

/// The OS signal a jar delivers for `signal`, for a program spyc runs itself.
#[cfg(unix)]
const fn local_signal(signal: JarSignal) -> rustix::process::Signal {
    use rustix::process::Signal;
    match signal {
        JarSignal::Interrupt => Signal::INT,
        JarSignal::Terminate => Signal::TERM,
        JarSignal::Kill => Signal::KILL,
        JarSignal::Stop => Signal::STOP,
        JarSignal::Continue => Signal::CONT,
        JarSignal::Hangup => Signal::HUP,
    }
}

type Spawned = (
    Box<dyn MasterPty + Send>,
    Box<dyn Read + Send>,
    InputWriter,
    Box<dyn portable_pty::Child + Send + Sync>,
);

/// What a host keeps of its program's jar.
struct JarFields {
    signals: Option<super::jar::Signals>,
    snapshots: Option<super::jar::SnapshotSink>,
    socket: Option<std::path::PathBuf>,
    adoption: Option<super::jar::Adoption>,
    facts: super::jar::JarFacts,
}

/// A jarred program's stand-ins, as a host holds them.
fn jar_parts(j: super::jar::Jarred) -> anyhow::Result<(Option<JarFields>, Spawned)> {
    let reader = j.master.try_clone_reader()?;
    let input = InputWriter::with_replies(j.master.take_writer()?, Some(j.replies))?;
    let fields = JarFields {
        signals: j.signals,
        snapshots: j.snapshots,
        socket: j.socket,
        adoption: j.adoption,
        facts: super::jar::JarFacts {
            process: j.process,
            unreached: j.unreached,
            program: j.program,
        },
    };
    Ok((Some(fields), (j.master, reader, input, j.child)))
}

/// `argv` on a PTY of spyc's own, unless the jar the start's record names
/// may still hold the program.
fn spawn_unless_held(
    spec: &PtySpec,
    argv: &[String],
    env: &[(String, String)],
) -> anyhow::Result<Spawned> {
    // SPYC-TRAP(jar-never-twice): a start whose record names a jar asks that
    // jar first, and never runs the program here beside it.
    if let Some(socket) = super::jar::held(spec.record, spec.record_process) {
        return Err(super::jar::StillRuns(socket.to_path_buf()).into());
    }
    spawn_native(spec, argv, env)
}

/// `argv` on a PTY of spyc's own.
fn spawn_native(
    spec: &PtySpec,
    argv: &[String],
    env: &[(String, String)],
) -> anyhow::Result<Spawned> {
    let (master, slave) = super::native_pty::open(PtySize {
        rows: spec.rows,
        cols: spec.cols,
        pixel_width: 0,
        pixel_height: 0,
    })?;
    // Start the writer before spawning the child, so a failed worker spawn
    // cannot strand a running child. No child input exists at this point.
    let reader = master.try_clone_reader()?;
    let input = InputWriter::new(master.take_writer()?)?;
    #[cfg(target_os = "macos")]
    settle_libnotify_before_fork();
    let child = super::native_pty::spawn(&slave, spec.cwd, argv, env)?;
    // We don't need our own handle on the slave — once the child
    // exits, the master read side will see EOF.
    drop(slave);
    Ok((
        Box::new(master),
        reader,
        input,
        Box::new(super::native_pty::Program(child)),
    ))
}

/// A program's output, noting once anything has been read from it.
struct Noting {
    reader: Box<dyn Read + Send>,
    wrote: Arc<AtomicBool>,
}

impl Read for Noting {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.reader.read(buf)?;
        if n > 0 {
            self.wrote.store(true, Ordering::Release);
        }
        Ok(n)
    }
}

/// Finish libnotify's one-time setup in this thread before
/// [`spawn_native`] starts a program (#1610). `native_pty`'s start is a
/// `posix_spawn`, which runs no fork handler; this is kept for a start that
/// forks.
///
/// In a fork's child,
/// macOS's fork handler `_notify_fork_child` takes libnotify's globals
/// through an `os_once` gate. If the fork lands while another thread is in
/// that gate's first pass, the child finds the gate held by a thread it
/// doesn't have, aborts ("os_once_t is corrupt", "crashed on child side of
/// fork pre-exec") and dies of `SIGKILL` before it runs anything.
/// `notify_is_valid_token` passes the same gate here and waits out a first
/// pass in progress, so the fork copies it finished. It went with the
/// jarless path that forked (#1612).
#[cfg(target_os = "macos")]
fn settle_libnotify_before_fork() {
    unsafe extern "C" {
        fn notify_is_valid_token(val: std::ffi::c_int) -> bool;
    }
    // SAFETY: `notify_is_valid_token` is libSystem's `<notify.h>` call: it
    // takes any int, passes no pointer, and only looks the token up in
    // libnotify's own table under libnotify's own lock.
    let _ = unsafe { notify_is_valid_token(0) };
}

/// Reader thread: pump bytes from the pty master into the channel
/// until EOF or the channel is dropped. Same shape as the pre-v1.5
/// `pane::reader_loop`.
fn reader_loop(
    mut reader: Box<dyn Read + Send>,
    tx: &mpsc::SyncSender<PtyEvent>,
    closed: &AtomicBool,
    wake: &Arc<Mutex<Option<Wake>>>,
) {
    // Clone the installed Wake out of the slot (dropping the guard) so the
    // CAS + fire() never run while holding the per-host lock — clippy
    // nursery discipline + never hold a lock across the wake's msg_tx.send.
    let load_wake = || {
        wake.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    };
    let mut buf = [0u8; 8192];
    loop {
        match reader.read(&mut buf) {
            // Ok(0) is EOF; Err is any I/O failure. Both mean the
            // child is gone.
            Ok(0) | Err(_) => {
                // Release (MVU Phase 3b, was Relaxed): publishes the close
                // so `Pane::drain_output`'s Acquire load of `closed_atomic`
                // observes it. The old 100 ms poll floor masked the missing
                // edge by re-polling; once PR2 deletes the floor the close
                // is observed ONLY when the worker's final wake drives a
                // `drain_output`, so the happens-before must be real.
                closed.store(true, Ordering::Release);
                let _ = tx.send(PtyEvent::Closed);
                // MVU Phase 3c: one final close-wake (AFTER the Release store
                // + the Closed send) so the woken main-loop drain observes
                // `newly_closed` within one wakeup. Fires through `None`
                // (no-op) on a deliberate teardown that cleared the slot.
                if let Some(w) = load_wake() {
                    (w.fire)();
                }
                return;
            }
            Ok(n) => {
                if tx.send(PtyEvent::Bytes(buf[..n].to_vec())).is_err() {
                    return; // Parent dropped the host.
                }
                // MVU Phase 3c: wake on the 0→1 edge only (collapse a byte
                // storm to one channel message); the main loop clears
                // `pending` before its drain (clear-before-read).
                if let Some(w) = load_wake()
                    && w.pending
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
                        .is_ok()
                {
                    (w.fire)();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Spin a small spec for `echo` so tests can spawn a quick
    /// finite child and observe drain → bytes → close.
    fn echo_spec() -> PtySpec<'static> {
        PtySpec {
            command: "echo hello",
            rows: 24,
            cols: 80,
            cwd: Path::new("/tmp"),
            env: &[],
            project_env: &[],
            term: "dumb",
            nudge_winch: false,
            debug_dump: false,
            exec_replace: false,
            capture_launch_env: false,
            jar: None,
            record: None,
            record_process: None,
        }
    }

    /// Drain test that doesn't fork a subprocess. We feed the
    /// reader-thread function a `std::io::Cursor` over a known
    /// byte buffer, then verify the pumped chunks come back out
    /// of the channel in order, followed by a `Closed` on EOF —
    /// exactly the contract every consumer (Pane,
    /// PendingCapture, BackgroundTask) depends on. No
    /// `pane_invocation`, no rc files, no parallel-load
    /// timing variance.
    ///
    /// This replaced an earlier `spawn_and_drain_echo` test that
    /// spawned a real `echo` and waited for it to exit. That
    /// test was flaky because PtyHost spawns through
    /// `$SHELL -i -c <cmd>` (interactive — pulls in the user's
    /// full rc-file load). Even on machines that pass it
    /// reliably, the deadline depends on the developer's shell
    /// config, which is the wrong shape for a unit test.
    #[test]
    fn reader_loop_pumps_bytes_then_signals_close() {
        let payload: Vec<u8> = b"alpha\nbeta\n".to_vec();
        let reader =
            Box::new(std::io::Cursor::new(payload.clone())) as Box<dyn std::io::Read + Send>;
        let (tx, rx) = std::sync::mpsc::sync_channel::<PtyEvent>(super::READER_CHANNEL_CAP);
        let closed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let closed_cl = std::sync::Arc::clone(&closed);

        let wake = std::sync::Arc::new(std::sync::Mutex::new(None));
        let thread = std::thread::spawn(move || {
            super::reader_loop(reader, &tx, &closed_cl, &wake);
        });

        // Collect events until we observe Closed. The reader
        // pumps in 8 KB chunks, then sees EOF (Cursor read
        // returns Ok(0)) and emits Closed.
        let mut got_bytes: Vec<u8> = Vec::new();
        let mut got_close = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !got_close && std::time::Instant::now() < deadline {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(PtyEvent::Bytes(b)) => got_bytes.extend_from_slice(&b),
                Ok(PtyEvent::Closed) => got_close = true,
                Err(_) => {}
            }
        }
        thread.join().unwrap();
        assert!(got_close, "reader_loop must emit Closed on EOF");
        assert_eq!(got_bytes, payload, "byte stream must round-trip in order");
    }

    /// Backpressure: with a cap-1 channel the reader MUST block between every
    /// 8 KB chunk (only one can sit in the channel at a time), yet every byte
    /// is still delivered in order with no loss, and the reader completes (no
    /// deadlock). This is the guarantee the bounded channel adds — a firehose
    /// child is throttled, not silently dropped or grown without limit. (The
    /// child-`write` throttle itself is the live-load-test concern.)
    #[test]
    fn reader_loop_bounded_channel_delivers_all_under_a_tight_cap() {
        let chunk = 8192usize;
        let mut payload: Vec<u8> = Vec::new();
        payload.extend(std::iter::repeat_n(b'A', chunk));
        payload.extend(std::iter::repeat_n(b'B', chunk));
        payload.extend(std::iter::repeat_n(b'C', chunk));
        let reader =
            Box::new(std::io::Cursor::new(payload.clone())) as Box<dyn std::io::Read + Send>;
        // cap 1: at most one chunk buffered → the reader blocks on every send
        // until the consumer recvs, exercising the backpressure path.
        let (tx, rx) = std::sync::mpsc::sync_channel::<PtyEvent>(1);
        let closed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let closed_cl = std::sync::Arc::clone(&closed);
        let wake = std::sync::Arc::new(std::sync::Mutex::new(None));
        let thread = std::thread::spawn(move || {
            super::reader_loop(reader, &tx, &closed_cl, &wake);
        });
        let mut got: Vec<u8> = Vec::new();
        let mut got_close = false;
        // Blocking recv (no poll): the reader can only finish after each chunk
        // clears the cap-1 channel, so a deadlock would hang the test.
        loop {
            match rx.recv() {
                Ok(PtyEvent::Bytes(b)) => got.extend_from_slice(&b),
                Ok(PtyEvent::Closed) => {
                    got_close = true;
                    break;
                }
                Err(_) => break,
            }
        }
        thread.join().unwrap();
        assert!(got_close, "Closed must arrive after every chunk drains");
        assert_eq!(got, payload, "all bytes delivered in order through cap-1");
        assert!(closed.load(std::sync::atomic::Ordering::Acquire));
    }

    /// MVU Phase 3c: with a `Some` wake slot, the reader fires on the byte
    /// 0→1 edge AND once on EOF — exactly two fires for one chunk (the
    /// output edge coalesces; the close-wake is unconditional). This is the
    /// wake that lets a main-loop-drained capture/task observe output + exit
    /// without the poll floor.
    #[test]
    fn reader_loop_some_slot_fires_on_output_and_close() {
        use std::sync::atomic::AtomicUsize;
        let payload = b"hello\n".to_vec();
        let reader = Box::new(std::io::Cursor::new(payload)) as Box<dyn std::io::Read + Send>;
        let (tx, rx) = std::sync::mpsc::sync_channel::<PtyEvent>(super::READER_CHANNEL_CAP);
        let closed = Arc::new(AtomicBool::new(false));
        let closed_cl = Arc::clone(&closed);
        let count = Arc::new(AtomicUsize::new(0));
        let count_cl = Arc::clone(&count);
        let wake = Arc::new(Mutex::new(Some(Wake {
            pending: Arc::new(AtomicBool::new(false)),
            fire: Arc::new(move || {
                count_cl.fetch_add(1, Ordering::Release);
            }),
        })));
        let wake_cl = Arc::clone(&wake);
        // rx stays alive in this scope so `tx.send` succeeds and the byte
        // fire actually runs (a dropped rx would early-return the Bytes arm).
        let thread =
            std::thread::spawn(move || super::reader_loop(reader, &tx, &closed_cl, &wake_cl));
        thread.join().unwrap();
        assert_eq!(
            count.load(Ordering::Acquire),
            2,
            "one output edge (coalesced) + one unconditional close wake"
        );
        assert!(closed.load(Ordering::Acquire));
        drop(rx);
    }

    /// A `None` slot (the `Pane` case — it wakes via its parser worker) must
    /// run the reader to completion with no fire and no panic.
    #[test]
    fn reader_loop_none_slot_is_silent() {
        let reader = Box::new(std::io::Cursor::new(b"x".to_vec())) as Box<dyn std::io::Read + Send>;
        let (tx, rx) = std::sync::mpsc::sync_channel::<PtyEvent>(super::READER_CHANNEL_CAP);
        let closed = Arc::new(AtomicBool::new(false));
        let closed_cl = Arc::clone(&closed);
        let wake = Arc::new(Mutex::new(None));
        let thread = std::thread::spawn(move || super::reader_loop(reader, &tx, &closed_cl, &wake));
        thread.join().unwrap();
        assert!(closed.load(Ordering::Acquire));
        drop(rx);
    }

    #[test]
    fn resize_updates_last_size_and_coalesces() {
        let mut host = PtyHost::spawn(echo_spec()).expect("spawn echo");
        assert_eq!(host.last_size, (24, 80));
        host.resize(30, 100).unwrap();
        assert_eq!(host.last_size, (30, 100));
        // Same dims again — should be coalesced (no error, but more
        // importantly no syscall side-effect; we can only verify by
        // confirming last_size is unchanged).
        host.resize(30, 100).unwrap();
        assert_eq!(host.last_size, (30, 100));
    }

    /// A stand-in for a program spyc has already reaped, whose pid now
    /// belongs to someone else (`stranger`): `try_wait` has its status.
    #[derive(Debug)]
    struct Reaped {
        stranger: u32,
    }

    impl portable_pty::ChildKiller for Reaped {
        fn kill(&mut self) -> std::io::Result<()> {
            Ok(())
        }
        fn clone_killer(&self) -> Box<dyn portable_pty::ChildKiller + Send + Sync> {
            Box::new(Self {
                stranger: self.stranger,
            })
        }
    }

    impl portable_pty::Child for Reaped {
        fn try_wait(&mut self) -> std::io::Result<Option<portable_pty::ExitStatus>> {
            Ok(Some(portable_pty::ExitStatus::with_exit_code(0)))
        }
        fn wait(&mut self) -> std::io::Result<portable_pty::ExitStatus> {
            Ok(portable_pty::ExitStatus::with_exit_code(0))
        }
        fn process_id(&self) -> Option<u32> {
            Some(self.stranger)
        }
    }

    /// Refuter round 2, R2-1: a program spyc has reaped is signalled by no
    /// number. Its pid may be anyone's by then: here a stranger's, a process
    /// in no group of its own, as a program short of `setsid` is. `:resume`
    /// after the program was killed from outside must not continue it.
    #[cfg(unix)]
    #[test]
    fn a_reaped_programs_number_is_never_signalled() {
        let mut stranger = std::process::Command::new("/bin/sleep")
            .arg("600")
            .spawn()
            .expect("start the stranger");
        let mut host = PtyHost::spawn(PtySpec {
            command: "exec cat",
            ..echo_spec()
        })
        .expect("a PTY start");
        let own = std::mem::replace(
            &mut host.child,
            Box::new(Reaped {
                stranger: stranger.id(),
            }),
        );
        let sent = host.signal(JarSignal::Stop);
        host.child = own;
        // `signal` kept the stand-in's status for the drain; it isn't the
        // real program's, whose shutdown would then never signal it.
        host.exit_status = None;
        host.shutdown(std::time::Duration::from_millis(500));
        let stopped = rustix::process::waitpid(
            rustix::process::Pid::from_raw(i32::try_from(stranger.id()).expect("a pid")),
            rustix::process::WaitOptions::UNTRACED | rustix::process::WaitOptions::NOHANG,
        );
        let _ = stranger.kill();
        let _ = stranger.wait();
        assert!(
            sent.is_err(),
            "a reaped program's pid was signalled: {sent:?}"
        );
        assert!(
            matches!(stopped, Ok(None)),
            "the stranger was stopped: {stopped:?}"
        );
    }

    /// A program signalled before it has a process group of its own (just
    /// started, short of `pty_child`'s `setsid`) still takes the signal.
    #[cfg(unix)]
    #[test]
    fn a_signal_reaches_a_program_with_no_group_of_its_own_yet() {
        let mut host = PtyHost::spawn(PtySpec {
            command: "exec cat",
            ..echo_spec()
        })
        .expect("a PTY start");
        let program = std::process::Command::new("/bin/sleep")
            .arg("600")
            .spawn()
            .expect("start sleep");
        let own = std::mem::replace(&mut host.child, Box::new(program));
        host.signal(JarSignal::Kill)
            .expect("the signal goes to the program itself");
        let status = host.child.wait().expect("reap sleep");
        host.child = own;
        host.shutdown(std::time::Duration::from_millis(500));
        assert!(!status.success(), "the program was killed: {status:?}");
    }

    /// A number with no group of its own is never signalled as a process:
    /// `tcgetpgrp`'s, or any other that isn't spyc's unreaped child.
    #[cfg(unix)]
    #[test]
    fn a_number_with_no_group_is_never_signalled_as_a_process() {
        let mut stranger = std::process::Command::new("/bin/sleep")
            .arg("600")
            .spawn()
            .expect("start the stranger");
        let sent = super::kill_group_checked(stranger.id(), rustix::process::Signal::STOP);
        let _ = stranger.kill();
        let _ = stranger.wait();
        assert!(
            sent.is_err(),
            "a number with no group was signalled: {sent:?}"
        );
    }

    #[test]
    fn process_id_is_some_after_spawn() {
        let host = PtyHost::spawn(echo_spec()).expect("spawn echo");
        assert!(host.process_id().is_some());
    }

    /// MVU Phase 5 PR8: `digest_exit` (the logic `reap_exit` delegates to)
    /// maps a clean status to `Exited { code: 0, success: true }`. Hermetic
    /// — constructs `ExitStatus` directly, so it neither spawns through
    /// `$SHELL -i` nor blocks on a real `wait()` (the spawn path here would
    /// reintroduce the rc-file coupling the drain tests above deliberately
    /// dropped).
    #[test]
    fn digest_exit_clean() {
        match digest_exit(Ok(portable_pty::ExitStatus::with_exit_code(0)), true) {
            ExitOutcome::Exited { code, success } => {
                assert_eq!(code, 0);
                assert!(success);
            }
            ExitOutcome::Errored(e) => panic!("expected clean exit, got error: {e}"),
            ExitOutcome::Killed(w) => panic!("expected clean exit, got {w}"),
        }
    }

    /// A non-zero code digests to `Exited { code, success: false }` — the
    /// capture path renders `"exit {code}"`, the task path
    /// `TaskStatus::Exited(code)`.
    #[test]
    fn digest_exit_nonzero() {
        match digest_exit(Ok(portable_pty::ExitStatus::with_exit_code(3)), true) {
            ExitOutcome::Exited { code, success } => {
                assert_eq!(code, 3);
                assert!(!success);
            }
            ExitOutcome::Errored(e) => panic!("expected exit 3, got error: {e}"),
            ExitOutcome::Killed(w) => panic!("expected exit 3, got {w}"),
        }
    }

    /// A signal death whose status doesn't name the signal by number is
    /// `success() == false` — so it takes the same `"exit {code}"` /
    /// `TaskStatus::Exited` branch as a non-zero exit, matching the pre-PR8
    /// `s.success()` test.
    #[test]
    fn digest_exit_signal_is_failure() {
        match digest_exit(Ok(portable_pty::ExitStatus::with_signal("SIGKILL")), true) {
            ExitOutcome::Exited { success, .. } => assert!(!success),
            ExitOutcome::Errored(e) => panic!("expected exited (signal), got error: {e}"),
            ExitOutcome::Killed(w) => panic!("expected exited (signal), got {w}"),
        }
    }

    /// A status naming the signal that killed the program digests to the
    /// words for it, with whether the program wrote anything first.
    #[test]
    fn digest_exit_names_the_signal_that_killed() {
        let killed =
            |wrote| match digest_exit(Ok(portable_pty::ExitStatus::with_signal("signal 9")), wrote)
            {
                ExitOutcome::Killed(words) => words,
                other => panic!("expected a kill, got {other:?}"),
            };
        assert_eq!(killed(true), "killed by SIGKILL");
        assert_eq!(killed(false), "killed by SIGKILL before it wrote anything");
    }

    /// A `wait()` error digests to `Errored` (the task path's
    /// `TaskStatus::Crashed` / the capture path's `"error: {msg}"`).
    #[test]
    fn digest_exit_error() {
        match digest_exit(Err(std::io::Error::other("boom")), true) {
            ExitOutcome::Errored(msg) => assert_eq!(msg, "boom"),
            ExitOutcome::Exited { .. } | ExitOutcome::Killed(_) => panic!("expected Errored"),
        }
    }
}

#[cfg(test)]
mod launch_env_tests {

    #[test]
    fn pane_launch_captures_the_final_child_home_environment() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().to_str().unwrap();
        let custom = tmp.path().join("custom");
        std::fs::create_dir(&custom).unwrap();
        let custom_text = custom.to_str().unwrap();
        for codex_home in ["", custom_text] {
            let pane = crate::pane::Pane::spawn_with_env(
                "cat",
                24,
                80,
                tmp.path(),
                &tmp.path().join("context"),
                &[("HOME", home), ("CODEX_HOME", codex_home)],
                std::sync::Arc::new(|| {}),
            )
            .unwrap();
            let expected = if codex_home.is_empty() {
                tmp.path().join(".codex")
            } else {
                custom.canonicalize().unwrap()
            };
            assert_eq!(
                {
                    let mut environment = None;
                    for _ in 0..500 {
                        environment = pane.host.launch_environment();
                        if environment.is_some() {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    crate::agent::codex_home::from_launch(
                        &environment.expect("post-rc environment"),
                        tmp.path(),
                    )
                },
                Some(expected)
            );
        }
    }
}
