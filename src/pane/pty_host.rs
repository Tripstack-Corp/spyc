//! Pty subprocess host shared by `Pane` and `BackgroundTask`.
//!
//! Both wrap the same kernel: spawn a pty, run a reader thread that
//! pumps bytes into a channel, expose a writer for the user side, hold
//! the master so we can resize and the child so we can reap. It is here once,
//! so both consumers reduce to a thin wrapper plus their own state (terminal
//! engine for `Pane`, flat byte buffer + lifecycle metadata for
//! `BackgroundTask`).
//!
//! Input delivery runs on a bounded worker queue: a stopped or non-reading
//! child may stall its writer, never the application event loop.
//!
//! A pane tab's program may run in a jar instead (`super::jar`), whose
//! stand-ins for the master and the child take the place of the PTY's. Every
//! signal to a jarred program then goes through its jar, never to a pid,
//! which may be another process's by then.

use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use portable_pty::{MasterPty, PtySize};
use spyc_jar::proto::JarSignal;

use super::PaneWake;
use super::in_hand::InHand;

#[cfg(test)]
mod closed_tests;
#[cfg(test)]
mod ended_tests;
mod ending;
mod exit;
#[cfg(test)]
mod inherit_tests;
mod input_writer;
mod jarred;
#[cfg(test)]
mod late_end_tests;
pub(super) mod native;
#[cfg(target_os = "macos")]
pub mod own_fds;
mod program_end;
mod reader;
mod reap;
#[cfg(test)]
mod reap_tests;
#[cfg(test)]
mod shell_tests;
#[cfg(test)]
mod stray_tests;
pub use exit::ExitOutcome;
use exit::digest_exit;
use input_writer::InputWriter;
pub use input_writer::MAX_BYTES as MAX_INPUT_BYTES;
pub use input_writer::{ReplyWriter, never_went};
pub use program_end::{ProgramEnd, Verdict};
pub use reader::Bell;
use reader::reader_loop;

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
/// Every container drains continuously (parser worker / per-tick drain) while
/// the loop runs, and a host being ended drops the receiver while its reader
/// reads on (`ending.rs`), so a `send` blocked there resolves.
const READER_CHANNEL_CAP: usize = 512;

/// The wake half of a pty consumer — a lost-wakeup-safe edge flag plus the
/// closure fired on its 0→1 transition. Used by Pane's parser worker (via
/// `adopt`) AND by the `PtyHost` reader thread for main-loop-drained
/// captures/tasks (installed at runtime via [`PtyHost::set_wake`], so a
/// `take_host`-reclaimed reader can be re-targeted). `fire` is type-erased
/// (`Arc<dyn Fn()>`), so no `Message` leaks into the kernel — the
/// `app → pane` layering stays one-directional.
#[derive(Clone)]
pub struct Wake {
    pub pending: Arc<AtomicBool>,
    pub fire: PaneWake,
}

/// Reader-thread → main-loop event. One message per chunk of pty
/// bytes, then exactly one `Closed` when the master sees EOF.
pub enum PtyEvent {
    /// Never empty from the reader: an empty chunk is a [`Bell`].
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
    /// (TERM, plus any caller `extra_env`). No size: the PTY has it, and an
    /// environment can't follow a resize (#1849).
    pub env: &'a [(&'a str, &'a str)],
    /// The project's `:setenv` variables, under every other entry.
    pub project_env: &'a [(String, String)],
    /// The shell that runs the command in place of the project's `$SHELL`
    /// (`crate::shell::pane_invocation`): what a copy of a session saved
    /// elsewhere starts by itself gets this machine's own (#1848).
    pub shell: Option<&'a str>,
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
    /// That jar as a process, when the record names it.
    pub record_process: Option<super::jar::JarProcess>,
    /// The program the tab had before (`super::earlier`).
    pub earlier: super::earlier::Earlier,
    /// What the tab knows of what this start starts.
    pub forget: super::earlier::Forget,
    /// A tab's start (`Pane::launch`) or a capture's: the guard on a jar this
    /// start started (`jar::start_mark::Unfinished`) stays armed in the host,
    /// for the start to take (`take_unfinished`) and finish (`finish_start`)
    /// once its pane is made (#2050) or its host is ready to land (#2137).
    pub keep_unfinished: bool,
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
    /// Where this spyc keeps that jar's token; `None` for one on another host.
    jar_tokens: Option<std::path::PathBuf>,
    /// That jar as a process, whether it couldn't be reached, and the program
    /// it runs, which only a welcome or a spawn's pid names (#1792): read
    /// through `jar_facts()`, never written outside this module.
    jar_facts: super::jar::JarFacts,
    /// The wait for the end of a jar that runs and couldn't be reached.
    unreached_exit: Option<super::jar::ExitWatch>,
    /// The start this host stands in for (`leave_start`).
    start: Option<super::jar::Watch>,
    /// Whether a start in the tab's place ran (`super::earlier::Forget`).
    pub forget: super::earlier::Forget,
    /// A program taken back from its jar, until the pane takes its snapshot.
    adoption: Option<super::jar::Adoption>,
    /// Its jar's word, once it comes, on whether its program was stopped
    /// ([`Self::found_suspended`]).
    suspended: Option<super::jar::SuspendedAnswer>,
    adopted: bool,
    /// Taken back from its jar by a start not finished yet (`finish_start`):
    /// one that panics leaves the program there.
    taking_back: bool,
    /// The guard on the jar this start started, while its pane is not made
    /// (`PtySpec::keep_unfinished`).
    unfinished: super::jar::start_mark::Unfinished,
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
    /// Ends the wait of whoever took `event_rx` ([`Self::bell`]).
    bell: Bell,
    /// Set by the reader thread when it sees EOF — exposes the
    /// closed state to whichever thread holds the parser. `closed`
    /// (below) is the main-thread-only mirror that also tracks
    /// whether we've harvested `exit_status` yet.
    pub closed_atomic: Arc<AtomicBool>,
    /// The host is being ended and nobody takes its output: the reader reads
    /// on all the same (`ending.rs`).
    untaken: Arc<AtomicBool>,
    pub closed: bool,
    pub exit_status: Option<portable_pty::ExitStatus>,
    pub last_size: (u16, u16),
    /// Every size the program was told after the one it started with.
    #[cfg(test)]
    pub told: Vec<(u16, u16)>,
    pub debug_dump: bool,
    /// Runtime-swappable wake slot the reader thread re-loads each iteration.
    /// `None` for a `Pane` (its parser worker wakes via its own `Wake`);
    /// `Some` for a main-loop-drained capture/task, installed via
    /// [`Self::set_wake`]. A slot (not a spawn-time closure) is required
    /// because `demote_pane_to_task` reclaims a host whose reader is already
    /// blocked in `read()` — only a slot can retro-target it. Cleared
    /// (`clear_wake_slot`) on promote / hard-kill so a teardown-racing
    /// close-wake fires through `None`.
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

impl PtyHost {
    /// Spawn `spec.command` in a fresh pty of `spec.rows × spec.cols`.
    /// Same machinery that `Pane::spawn_with_env` and `spawn_capture`
    /// used pre-v1.5; consumers now share it.
    pub fn spawn(spec: PtySpec) -> anyhow::Result<Self> {
        // A test's program runs in the run's slot (`crate::test_jars`).
        #[cfg(test)]
        crate::test_jars::take_slot();
        let reads = Self::reads()?;
        let (shell, mut shell_args) = crate::shell::pane_invocation(
            spec.command,
            spec.exec_replace,
            spec.project_env,
            spec.shell,
        );
        let launch_env = if spec.capture_launch_env && !spec.command.trim().is_empty() {
            Some(super::launch_env::prepare(&mut shell_args, spec.env)?)
        } else {
            None
        };
        // First, so spyc's own keys (TERM/…) win on collision.
        let mut env = spec.project_env.to_vec();
        env.push(("TERM".into(), spec.term.into()));
        env.extend(
            spec.env
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string())),
        );

        let mut argv = vec![shell];
        argv.extend(shell_args);
        // SPYC-TRAP(jar-or-nothing): a program asked for in a jar runs in one
        // or not at all; only an overlay, or a tab or capture with jars off, runs
        // on a PTY of spyc's.
        // #2050: from the moment it has started a jar, a start that fails or
        // panics drops `unfinished`, which tells that jar to end.
        let mut unfinished = super::jar::start_mark::Unfinished::NONE;
        let (jar, spawned) = match &spec.jar {
            Some(jar) => {
                let j = super::jar::spawn(
                    jar,
                    spec.command,
                    &argv,
                    spec.cwd,
                    (spec.rows, spec.cols),
                    &env,
                    (spec.earlier, &spec.forget),
                )?;
                unfinished = super::jar::start_mark::Unfinished::for_started_jar(
                    Some(&jar.place),
                    j.socket.as_deref(),
                    j.signals.clone(),
                    j.adoption.is_some(),
                    j.left_to_end(),
                    &spec.forget,
                );
                jar_parts(j)?
            }
            None => (None, spawn_unless_held(&spec, &argv, &env)?),
        };
        let adopted = jar.as_ref().and_then(|j| j.adoption.as_ref());
        let size = adopted.map_or((spec.rows, spec.cols), |a| a.size);
        let mut host = Self::running(reads, spawned, size, spec.debug_dump);
        host.launch_env = launch_env;
        host.forget = spec.forget.clone();
        if let Some(jar) = jar {
            host.set_jar(jar);
        } else {
            // What a start in this tab's place looks for: the program itself,
            // by pid and start.
            host.jar_facts = super::jar::JarFacts::spawned(host.child.process_id());
        }
        if spec.nudge_winch {
            // Send SIGWINCH so rc-file shells re-query the pty size
            // and render their first prompt at the right geometry.
            let _ = host.master.resize(PtySize {
                rows: size.0,
                cols: size.1,
                pixel_width: 0,
                pixel_height: 0,
            });
        }
        if spec.keep_unfinished {
            host.unfinished = unfinished;
        } else {
            host.finish_start(unfinished);
        }
        Ok(host)
    }

    /// A host around a program already running in a jar, or a stand-in's.
    pub(crate) fn around_jar(j: super::jar::Jarred, size: (u16, u16)) -> anyhow::Result<Self> {
        let reads = Self::reads()?;
        let (jar, spawned) = jar_parts(j)?;
        let mut host = Self::running(reads, spawned, size, false);
        if let Some(jar) = jar {
            host.set_jar(jar);
        }
        Ok(host)
    }

    fn set_jar(&mut self, jar: JarFields) {
        self.jar = jar.signals;
        self.snapshots = jar.snapshots;
        self.jar_socket = jar.socket;
        self.jar_tokens = jar.tokens;
        self.jar_facts = jar.facts;
        self.start = jar.start;
        self.adopted = jar.adoption.is_some();
        self.taking_back = self.adopted;
        self.adoption = jar.adoption;
        self.suspended = (self.adoption.as_mut()).and_then(|a| a.suspended.take());
    }

    /// The adoption's snapshot, once: the pane's engine starts from it.
    pub const fn take_adoption(&mut self) -> Option<super::jar::Adoption> {
        self.adoption.take()
    }

    /// Whether the snapshot its jar was taken back with says the program asked
    /// for pastes to be marked. It restores the whole screen, so off the loop.
    pub fn snapshot_marks_pastes(&self) -> bool {
        use super::engine::{Engine as _, TerminalScreen as _};
        (self.adoption.as_ref())
            .and_then(|a| a.snapshot.as_ref())
            .is_some_and(|s| {
                super::jar::snapshots::engine_from(s, (s.rows, s.cols))
                    .screen()
                    .bracketed_paste()
            })
    }

    /// The thread a host's reader will run on.
    fn reads() -> anyhow::Result<InHand<Reads>> {
        InHand::start(|(reader, tx, closed, no_taker, wake)| {
            reader_loop(reader, &tx, &closed, &no_taker, &wake);
        })
    }

    /// The host of a running program, its reader given to the thread `reads`.
    fn running(
        reads: InHand<Reads>,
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
        let tx = Arc::new(tx);
        let bell = Bell::of(&tx);
        let closed_atomic = Arc::new(AtomicBool::new(false));
        let closed_flag = Arc::clone(&closed_atomic);
        // The wake slot the reader re-loads each iteration. Starts empty; a
        // capture/task installs its wake via `set_wake`.
        let wake: Arc<Mutex<Option<Wake>>> = Arc::new(Mutex::new(None));
        let wake_reader = Arc::clone(&wake);
        let untaken = Arc::new(AtomicBool::new(false));
        let no_taker = Arc::clone(&untaken);
        reads.give((reader, tx, closed_flag, no_taker, wake_reader));
        Self {
            launch_env: None,
            jar: None,
            snapshots: None,
            jar_socket: None,
            jar_tokens: None,
            jar_facts: super::jar::JarFacts::NONE,
            unreached_exit: None,
            start: None,
            forget: super::earlier::Forget::default(),
            adoption: None,
            suspended: None,
            adopted: false,
            taking_back: false,
            unfinished: super::jar::start_mark::Unfinished::NONE,
            wake,
            master,
            input,
            child,
            event_rx: Some(event_rx),
            bell,
            closed_atomic,
            untaken,
            closed: false,
            exit_status: None,
            last_size: size,
            #[cfg(test)]
            told: Vec::new(),
            debug_dump,
        }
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

    /// The bell of the receiver [`Self::take_event_rx`] gave: rung, a wait on
    /// it ends with no output.
    pub fn bell(&self) -> Bell {
        self.bell.clone()
    }

    /// Install (or replace) the reader-thread wake. Called when a host enters
    /// a main-loop-drained container (capture/task) and on each
    /// `:fg`/`^Z`/demote transition — a single atomic store re-targets the
    /// already-running reader. The reader re-loads the slot per iteration, so
    /// this takes effect on the next chunk/EOF.
    pub fn set_wake(&self, w: Wake) {
        *self
            .wake
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(w);
    }

    /// Fire the installed wake once, now. Called right after `set_wake` so
    /// any bytes the reader delivered during the install window (slot was
    /// `None`, so the reader fired nothing) get drained within one wakeup
    /// rather than waiting for the reader's next chunk or its end. No-op when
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

    /// Clear the wake slot (back to `None`). Used on promote (host → Pane,
    /// which installs its own parser-worker wake) and on hard-kill, so a
    /// teardown-racing close-wake fires through `None` and never targets a
    /// container the host just left.
    pub fn clear_wake_slot(&self) {
        *self
            .wake
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }

    /// Clear the wake edge flag (clear-before-read). The main loop calls this
    /// as the FIRST statement before `drain()` at each capture/task drain
    /// site — never inside `drain()` — so a chunk racing the clear re-arms
    /// the producer CAS and re-sends (at most one redundant wake, never a
    /// lost final chunk). No-op when no wake is set.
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
        // Read before the channel, which has all the reader read by then. A
        // tab's parser may have taken the close, its host a task's since.
        let read_out = self.closed_atomic.load(Ordering::Acquire);
        let mut closes = false;
        let Some(rx) = self.event_rx.as_ref() else {
            return DrainResult {
                newly_closed: false,
            };
        };
        while let Ok(event) = rx.try_recv() {
            if self.debug_dump
                && let PtyEvent::Bytes(ref bytes) = event
            {
                super::append_pty_debug(bytes);
            }
            match event {
                // The bell of a pane this host was.
                PtyEvent::Bytes(bytes) if bytes.is_empty() => {}
                PtyEvent::Bytes(bytes) => {
                    if let Some(jar) = &self.snapshots {
                        jar.count_read(bytes.len());
                    }
                    on_bytes(&bytes);
                }
                PtyEvent::Closed => closes = true,
            }
        }
        let newly_closed = !self.closed && (closes || read_out);
        if closes || newly_closed {
            self.closed = true;
            // Non-blocking harvest — never call wait() here,
            // it blocks the render loop. mark_exited (a
            // helper on the consumer) can retry on
            // subsequent ticks.
            if let Ok(Some(status)) = self.child.try_wait() {
                self.exit_status = Some(status);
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
    /// The kill targets the pgid `native::spawn` `setsid`'d at spawn, so it
    /// reaches an `exec`'d server (same PID) too.
    pub fn reap_exit(&mut self) -> ExitOutcome {
        if let Some(status) = self.exit_status.take() {
            return digest_exit(Ok(status));
        }
        let deadline = std::time::Instant::now() + REAP_GRACE;
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => return digest_exit(Ok(status)),
                Ok(None) => {
                    if std::time::Instant::now() >= deadline {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(e) => return digest_exit(Err(e)),
            }
        }
        // EXPIRY: a program with no jar that still runs once the grace is up,
        // its output closed, is killed with its process group: work it does
        // past that is cut short, and it reads as ended by signal 9 (#1927).
        #[cfg(unix)]
        if let Some(pid) = self.child.process_id() {
            self.signal_group(Some(pid), JarSignal::Kill);
        } else {
            let _ = self.child.kill();
        }
        #[cfg(not(unix))]
        let _ = self.child.kill();
        digest_exit(self.child.wait())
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
        #[cfg(test)]
        self.told.push((rows, cols));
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
    /// none of it sent (#1430).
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
    fn signal_group(&self, pid: Option<u32>, signal: JarSignal) {
        // SPYC-TRAP(jar-signals-through-the-jar): never `pid` for a jarred
        // program; after its exit the pid may be anyone's.
        if let Some(jar) = &self.jar {
            if !jar.handed_over() {
                let _ = jar.send(signal);
            }
            return;
        }
        if let Some(pid) = pid {
            kill_group(pid, local_signal(signal));
        }
    }

    /// Signal the program's process group, as `:pause`, `:resume` and a
    /// task's `^C` do: through its jar when it runs in one.
    #[cfg(unix)]
    pub fn signal(&self, signal: JarSignal) -> anyhow::Result<()> {
        if let Some(jar) = &self.jar {
            return Ok(jar.send(signal)?);
        }
        let pid = self
            .process_id()
            .ok_or_else(|| anyhow::anyhow!("no process to signal"))?;
        kill_group_checked(pid, local_signal(signal))
    }

    /// Signal the job in the PTY's foreground, as a capture's `^C` and `^\\`
    /// do: locally that group (`tcgetpgrp`), else the program's. A jarred
    /// program's jar is asked, and it reads the foreground group from the PTY
    /// it holds: an interrupt goes to that group, a kill to it and to the
    /// program's (`spyc_jar`'s `life::deliver`). No number the jar reported is
    /// signalled.
    #[cfg(unix)]
    pub fn signal_foreground(&self, signal: JarSignal) -> anyhow::Result<()> {
        if let Some(jar) = &self.jar {
            return Ok(jar.send(signal)?);
        }
        let pgrp = self
            .foreground_pgrp()
            .or_else(|| self.process_id())
            .ok_or_else(|| anyhow::anyhow!("no process group to signal"))?;
        kill_group_checked(pgrp, local_signal(signal))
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

    /// Whether the pane has parsed up to where its jar was when it was taken
    /// back; a pane with nothing to replay has.
    pub fn replay_ended(&self) -> bool {
        self.snapshots
            .as_ref()
            .is_none_or(super::jar::SnapshotSink::replay_ended)
    }

    /// Whether the pane, taken back from its jar, has parsed up to where the
    /// jar was and found the kitty keyboard flags off there.
    pub fn replay_ended_with_flags_off(&self) -> bool {
        self.snapshots
            .as_ref()
            .is_some_and(super::jar::SnapshotSink::replay_ended_with_flags_off)
    }
}

impl Drop for PtyHost {
    fn drop(&mut self) {
        if self.closed {
            // Its terminal closed, which its program can outlive (#1936).
            if self.outlived_its_terminal() {
                reap::end_beside(
                    std::mem::replace(&mut self.child, Box::new(reap::HandedOff)),
                    reap::END_GRACE,
                );
            }
            return;
        }
        // SPYC-TRAP(panic-severs-jars): a host dropped as a panic that ends
        // spyc unwinds is in a crash, not a quit: its jar is told nothing, and
        // keeps the program. The sever keeps it, not a Kill left unsent: one
        // queued before the sever goes with the connection. A panic spyc
        // outlives, a worker's it caught, ends the program as a quit does,
        // but one that stopped a take-back: that program isn't the start's to
        // end (#2134). A stand-in's start is left as it stands (#2556).
        if std::thread::panicking()
            && ((self.taking_back && self.jarred())
                || (crate::terminal::a_panic_here_ends_spyc()
                    && (self.leave_start() || self.jarred())))
        {
            self.sever_jar();
            return;
        }
        if let Some(pid) = self.child.process_id() {
            #[cfg(unix)]
            self.signal_group(Some(pid), JarSignal::Kill);
        } else {
            let _ = self.child.kill();
        }
        // A jarred program is its jar's child, and the jar reaps it. A program
        // of spyc's own that the kill hasn't ended yet is waited for beside
        // the UI thread, never on it.
        if self.jar.is_none() && matches!(self.child.try_wait(), Ok(None)) {
            reap::reap_beside(std::mem::replace(
                &mut self.child,
                Box::new(reap::HandedOff),
            ));
        }
    }
}

/// `kill(-pid, sig)` — send a signal to the process group leadered by
/// `pid`. `native::spawn` calls `setsid` on spawn, so child PID == group
/// leader; sending to `-pid` reaches grandchildren too. Errors are
/// swallowed (matches the old `libc::kill` call which dropped the
/// return value); failure modes are "already-gone" and we don't care.
#[cfg(unix)]
/// `bytes` in MiB, for a message.
#[allow(clippy::cast_precision_loss)]
fn mb(bytes: usize) -> f64 {
    bytes as f64 / f64::from(1u32 << 20)
}

fn kill_group(pid: u32, sig: rustix::process::Signal) {
    if let Some(rpid) = rustix::process::Pid::from_raw(pid as i32) {
        let _ = rustix::process::kill_process_group(rpid, sig);
    }
}

/// [`kill_group`], its failure returned: a user's `:pause` or `^C` says
/// when the signal didn't go.
#[cfg(unix)]
fn kill_group_checked(pid: u32, sig: rustix::process::Signal) -> anyhow::Result<()> {
    let rpid = i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
        .ok_or_else(|| anyhow::anyhow!("no process group {pid}"))?;
    rustix::process::kill_process_group(rpid, sig)
        .map_err(|e| anyhow::anyhow!("signal process group {pid}: {e}"))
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

/// What [`reader_loop`] works on.
type Reads = (
    Box<dyn Read + Send>,
    Arc<mpsc::SyncSender<PtyEvent>>,
    Arc<AtomicBool>,
    Arc<AtomicBool>,
    Arc<Mutex<Option<Wake>>>,
);

/// What a host keeps of its program's jar.
struct JarFields {
    signals: Option<super::jar::Signals>,
    snapshots: Option<super::jar::SnapshotSink>,
    socket: Option<std::path::PathBuf>,
    tokens: Option<std::path::PathBuf>,
    adoption: Option<super::jar::Adoption>,
    facts: super::jar::JarFacts,
    start: Option<super::jar::Watch>,
}

/// A jarred program's stand-ins, as a host holds them.
fn jar_parts(j: super::jar::Jarred) -> anyhow::Result<(Option<JarFields>, Spawned)> {
    let facts = super::jar::JarFacts::welcomed(&j);
    let reader = j.master.try_clone_reader()?;
    #[cfg(debug_assertions)]
    if j.signals.is_some() {
        spyc_jar::panic_at::reached(spyc_jar::panic_at::Point::TuiJarParts);
        if spyc_jar::panic_at::fails_at(spyc_jar::panic_at::Point::TuiJarPartsErr) {
            anyhow::bail!("a failure at tui.jar-parts.err, as asked");
        }
    }
    let input = InputWriter::with_replies(j.master.take_writer()?, Some(j.replies), facts)?;
    let fields = JarFields {
        signals: j.signals,
        snapshots: j.snapshots,
        socket: j.socket,
        tokens: j.tokens,
        adoption: j.adoption,
        facts,
        start: j.start,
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
    let (master, slave) = native::open(PtySize {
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
    let marked = super::jar::start_mark::mark_native(&spec.forget)?;
    let super::earlier::Started::Pty(child) = super::earlier::start_program(
        spec.earlier,
        &spec.forget,
        super::earlier::How::Pty(super::earlier::PtyStart {
            slave: &slave,
            argv,
            cwd: spec.cwd,
            env,
        }),
    )?
    else {
        anyhow::bail!("a start on a PTY started no program there");
    };
    if let Some(mut marked) = marked {
        marked.runs(child.process_id().and_then(super::jar::process_of));
        marked.keep();
    }
    // We don't need our own handle on the slave — once the child
    // exits, the master read side will see EOF.
    drop(slave);
    Ok((Box::new(master), reader, input, child))
}

/// Finish libnotify's one-time setup in this thread before
/// [`spawn_native`] forks (#1610).
///
/// `native::spawn` forks, since its `pre_exec` needs a fork. In the child,
/// macOS's fork handler `_notify_fork_child` takes libnotify's globals
/// through an `os_once` gate. If the fork lands while another thread is in
/// that gate's first pass, the child finds the gate held by a thread it
/// doesn't have, aborts ("os_once_t is corrupt", "crashed on child side of
/// fork pre-exec") and dies of `SIGKILL` before it runs anything.
/// `notify_is_valid_token` passes the same gate here and waits out a first
/// pass in progress, so the fork copies it finished. It goes with the
/// jarless path that forks (#1612), and with a foreground child's start,
/// which forks for its step before `exec` (#2136).
#[cfg(target_os = "macos")]
pub fn settle_libnotify_before_fork() {
    unsafe extern "C" {
        fn notify_is_valid_token(val: std::ffi::c_int) -> bool;
    }
    // SAFETY: `notify_is_valid_token` is libSystem's `<notify.h>` call: it
    // takes any int, passes no pointer, and only looks the token up in
    // libnotify's own table under libnotify's own lock.
    let _ = unsafe { notify_is_valid_token(0) };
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
            shell: None,
            term: "dumb",
            nudge_winch: false,
            debug_dump: false,
            exec_replace: false,
            capture_launch_env: false,
            jar: None,
            record: None,
            record_process: None,
            earlier: crate::pane::earlier::Earlier::None,
            forget: crate::pane::earlier::Forget::default(),
            keep_unfinished: false,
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
            super::reader_loop(reader, &tx, &closed_cl, &AtomicBool::new(false), &wake);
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
            super::reader_loop(reader, &tx, &closed_cl, &AtomicBool::new(false), &wake);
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

    /// With a `Some` wake slot, the reader fires on the byte 0→1 edge AND
    /// once on EOF — exactly two fires for one chunk (the output edge
    /// coalesces; the close-wake is unconditional). This is the wake that
    /// lets a main-loop-drained capture/task observe output + exit without
    /// polling.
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
        let thread = std::thread::spawn(move || {
            super::reader_loop(reader, &tx, &closed_cl, &AtomicBool::new(false), &wake_cl);
        });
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
        let thread = std::thread::spawn(move || {
            super::reader_loop(reader, &tx, &closed_cl, &AtomicBool::new(false), &wake);
        });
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

    /// #1849: after a resize, what a tab's program starts reads the new size
    /// from its terminal, and no starting size from its environment.
    #[test]
    fn a_tabs_program_reads_the_size_after_a_resize_not_the_start() {
        let mut host = PtyHost::spawn(PtySpec {
            command: "read go; env | grep -E '^(COLUMNS|LINES)='; stty size",
            ..echo_spec()
        })
        .expect("spawn the program");
        host.resize(27, 160).expect("resize");
        host.write_all(b"\n").expect("let it go on");
        let events = host.event_rx.take().expect("the output");
        let mut out = Vec::new();
        while let Ok(PtyEvent::Bytes(bytes)) = events.recv() {
            out.extend_from_slice(&bytes);
        }
        let out = String::from_utf8_lossy(&out);
        assert!(out.contains("27 160"), "premise: the new size: {out:?}");
        assert!(
            !out.contains("COLUMNS=") && !out.contains("LINES="),
            "a size that can't follow a resize: {out:?}"
        );
    }

    #[test]
    fn process_id_is_some_after_spawn() {
        let host = PtyHost::spawn(echo_spec()).expect("spawn echo");
        assert!(host.process_id().is_some());
    }

    /// `digest_exit` (the logic `reap_exit` delegates to) maps a clean status
    /// to `Ended(Code(0))`. Hermetic — constructs `ExitStatus` directly, so
    /// it neither spawns through `$SHELL -i` nor blocks on a real `wait()`
    /// (the spawn path here would reintroduce the rc-file coupling the drain
    /// tests above deliberately dropped).
    #[test]
    fn digest_exit_clean() {
        match digest_exit(Ok(portable_pty::ExitStatus::with_exit_code(0))) {
            ExitOutcome::Ended(end) => assert_eq!(end, ProgramEnd::Code(0)),
            ExitOutcome::Errored(e) => panic!("expected clean exit, got error: {e}"),
        }
    }

    /// A non-zero code digests to its code: the capture path renders
    /// `"exit {code}"`, the task path `TaskStatus::Exited`.
    #[test]
    fn digest_exit_nonzero() {
        match digest_exit(Ok(portable_pty::ExitStatus::with_exit_code(3))) {
            ExitOutcome::Ended(end) => assert_eq!(end, ProgramEnd::Code(3)),
            ExitOutcome::Errored(e) => panic!("expected exit 3, got error: {e}"),
        }
    }

    /// A signal death digests to its signal, a failure, never to the code 1
    /// `exit_code()` gives it.
    #[test]
    fn digest_exit_signal_is_failure() {
        match digest_exit(Ok(portable_pty::ExitStatus::with_signal("signal 9"))) {
            ExitOutcome::Ended(end) => {
                assert_eq!(end, ProgramEnd::Signal(9));
                assert_eq!(end.verdict(), Verdict::Failed);
            }
            ExitOutcome::Errored(e) => panic!("expected exited (signal), got error: {e}"),
        }
    }

    /// #1934: an exit a jar couldn't learn digests to `Unknown`, never to
    /// code 1, which a capture or a task showed as "exit 1".
    #[test]
    fn an_exit_a_jar_couldnt_learn_isnt_digested_as_code_1() {
        let status = portable_pty::ExitStatus::with_signal(crate::pane::jar::EXIT_UNKNOWN);
        match digest_exit(Ok(status)) {
            ExitOutcome::Ended(end) => assert_eq!(end, ProgramEnd::Unknown),
            ExitOutcome::Errored(e) => panic!("expected an unknown end, got error: {e}"),
        }
    }

    /// A `wait()` error digests to `Errored` (the task path's
    /// `TaskStatus::Crashed` / the capture path's `"error: {msg}"`).
    #[test]
    fn digest_exit_error() {
        match digest_exit(Err(std::io::Error::other("boom"))) {
            ExitOutcome::Errored(msg) => assert_eq!(msg, "boom"),
            ExitOutcome::Ended(_) => panic!("expected Errored"),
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

#[cfg(test)]
mod panic_drop_tests {
    //! #1875: a panic is a crash, not a quit. A host dropped as a panic that
    //! ends spyc unwinds ends its jar's connection as a crash would and leaves
    //! the jar running; one dropped otherwise, as a quit drops a task's or a
    //! caught panic a start's, has its jar kill the program.

    use spyc_jar::proto::{JarSignal, Msg};

    use crate::pane::jar::fake::{Heard, host_in_fake_jar};

    /// A process for the fake jar to name as its program, which nothing here
    /// may signal, ended when the test ends.
    struct Bystander(std::process::Child);

    impl Bystander {
        fn start() -> Self {
            use crate::fork_lock::Fork;
            Self(
                std::process::Command::new("sleep")
                    .arg("60")
                    .fork_spawn()
                    .expect("start a bystander"),
            )
        }
    }

    impl Drop for Bystander {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// A panic that ends spyc, the UI thread's, is a crash, not a quit: a
    /// jarred host it drops tells the jar nothing. The connection closes, and
    /// the jar runs on with its program for the next spyc to take back.
    #[test]
    fn a_host_dropped_as_its_thread_panics_tells_its_jar_nothing() {
        let bystander = Bystander::start();
        let (jar, host) = host_in_fake_jar(bystander.0.id());
        let connection = host.jar_signals().expect("premise: the host is jarred");
        let worker = std::thread::spawn(move || {
            crate::terminal::this_thread_runs_the_tui();
            let _host = host;
            panic!("a bug, the host held");
        });
        assert!(worker.join().is_err(), "premise: the worker panicked");
        assert!(
            connection.closing(),
            "a panic that ends spyc dropped the host without ending its jar's connection"
        );
        // Every frame until the connection closes, which the host's sever
        // has begun.
        let frames = jar.rest();
        assert!(
            !frames.iter().any(|m| matches!(m, Msg::Signal { .. })),
            "a panic is a crash, not a quit, but the jar was told to signal its program: {frames:?}"
        );
    }

    /// Only a panic that ends spyc is a crash. A worker's panic it catches (a
    /// tab's start's, `app::landing::spawn_worker`) is a bug spyc outlives: a
    /// host dropped as it unwinds has its jar kill the program, as when the
    /// start fails any other way, so no program runs on that no spyc knows.
    #[test]
    fn a_host_dropped_in_a_panic_spyc_outlives_has_its_jar_kill_the_program() {
        let bystander = Bystander::start();
        let (jar, host) = host_in_fake_jar(bystander.0.id());
        let worker = std::thread::spawn(move || {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                let _host = host;
                panic!("a bug in a start, the host held");
            }))
        });
        let caught = worker.join().expect("the worker catches its panic");
        assert!(caught.is_err(), "premise: the worker panicked");
        let frames = jar.rest();
        assert!(
            frames.iter().any(|m| matches!(
                m,
                Msg::Signal { signal } if JarSignal::from_wire(*signal) == Some(JarSignal::Kill)
            )),
            "spyc outlives this panic, but its jar wasn't told to kill the program: {frames:?}"
        );
    }

    /// #2134: a take-back that panics on its worker, its host made and its
    /// pane not, leaves the program in its jar, which is told nothing. Once
    /// the pane is made the program is the tab's, and a later panic spyc
    /// outlives ends it as any other's.
    #[test]
    fn a_host_dropped_in_a_panicking_take_back_tells_its_jar_nothing() {
        for finished in [false, true] {
            let bystander = Bystander::start();
            let (jar, mut host) = host_in_fake_jar(bystander.0.id());
            host.taking_back = true;
            if finished {
                host.finish_start(crate::pane::jar::start_mark::Unfinished::NONE);
            }
            let worker = std::thread::spawn(move || {
                let _host = host;
                panic!("a bug in a take-back, the host held");
            });
            assert!(worker.join().is_err(), "premise: the worker panicked");
            let frames = jar.rest();
            let killed = frames.iter().any(|m| {
                matches!(
                    m,
                    Msg::Signal { signal }
                        if JarSignal::from_wire(*signal) == Some(JarSignal::Kill)
                )
            });
            assert_eq!(
                killed, finished,
                "the jar told to kill its program, the take-back finished {finished}: {frames:?}"
            );
        }
    }

    /// A crash's sever is what keeps the program, not only that no Kill is
    /// sent: a Kill queued before the panic, behind frames the jar hasn't
    /// read, is never written. A host dropped without its sever would write
    /// what it had queued, the Kill too, once the jar reads again.
    #[test]
    fn a_kill_queued_before_a_crash_goes_with_the_connection() {
        let bystander = Bystander::start();
        let (jar, host) = host_in_fake_jar(bystander.0.id());
        let connection = host.jar_signals().expect("premise: the host is jarred");
        let held = jar.hold();
        // More than the connection holds, so what is queued after waits in the
        // outbox until the jar reads.
        for _ in 0..200_000 {
            host.signal(JarSignal::Continue)
                .expect("premise: a frame is queued");
        }
        host.signal(JarSignal::Kill)
            .expect("premise: the Kill is queued");
        let worker = std::thread::spawn(move || {
            crate::terminal::this_thread_runs_the_tui();
            let _host = host;
            panic!("a bug, a Kill queued");
        });
        assert!(worker.join().is_err(), "premise: the worker panicked");
        assert!(
            connection.closing(),
            "a crash dropped the host without its sever: the connection stays open, and the Kill \
             it had queued goes once the jar reads again"
        );
        held.go_on();
        // Until the connection closes, which the sever has begun, or the Kill
        // comes.
        loop {
            match jar.heard() {
                Heard::Frame(Msg::Signal { signal })
                    if JarSignal::from_wire(signal) == Some(JarSignal::Kill) =>
                {
                    panic!("a crash wrote the Kill it had queued");
                }
                Heard::Frame(_) => {}
                Heard::Closed => break,
            }
        }
    }

    /// The control: a host dropped with no panic, as a quit drops one, has its
    /// jar kill the program.
    #[test]
    fn a_host_dropped_otherwise_has_its_jar_kill_the_program() {
        let bystander = Bystander::start();
        let (jar, host) = host_in_fake_jar(bystander.0.id());
        drop(host);
        let signal = loop {
            if let Msg::Signal { signal } = jar.next() {
                break signal;
            }
        };
        assert_eq!(JarSignal::from_wire(signal), Some(JarSignal::Kill));
    }
}
