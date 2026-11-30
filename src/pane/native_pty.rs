//! A pane's PTY of spyc's own (#1334). Its master and slave are close-on-exec
//! from the call that opens each, so a child that another thread starts while
//! a pane opens can't get either, and keep the program's terminal open after
//! the program ends. portable-pty's `openpty` marked them close-on-exec only
//! after opening them, and spawns only on a slave it opened itself, so spyc
//! opens the PTY and starts the program here. portable-pty's `MasterPty` and
//! `Child` stay the interface the rest of the pane uses.
//!
//! The program starts through spyc's own binary, as `spyc --pty-child …`
//! ([`pty_child`]), which leads a session of its own, takes the PTY as its
//! controlling terminal and `exec`s the program, as the jar's `pty-child`
//! does. So std starts it with `posix_spawn` and no `pre_exec`: a
//! `pre_exec` makes std fork, and on macOS std then waits on a status pipe it
//! marks close-on-exec only after making it, which a child another thread
//! starts in that moment can hold, holding the start with it. The `exec`s
//! reset the handlers spyc installs to their defaults. What spyc ignores
//! (`SIGTTOU`) stays ignored, and the program inherits the spawning thread's
//! signal mask, which spyc never blocks. Descriptors spyc opened are
//! close-on-exec, as std opens them. A descriptor a library left without it
//! reaches the program, where portable-pty closed every one past the
//! standard streams.
//!
//! `SHELL` and `HOME`, when spyc's environment lacks them, come from the
//! password database through `getpwuid_r` (#1325).
//!
//! On macOS the binary is spyc's image as [`pin`] pins it, so a tab starts
//! through the spyc that runs even once an install has replaced its file.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, bail};
use portable_pty::{MasterPty, PtySize};
use rustix::fs::Access;

mod pin;

/// `O_NOCTTY`: neither end becomes spyc's controlling terminal.
fn no_ctty() -> anyhow::Result<i32> {
    i32::try_from(rustix::fs::OFlags::NOCTTY.bits()).context("O_NOCTTY")
}

/// Open a PTY of `size`: its master, and its slave for [`spawn`]. std opens
/// every file with `O_CLOEXEC`.
pub(super) fn open(size: PtySize) -> anyhow::Result<(Master, File)> {
    let file = File::options()
        .read(true)
        .write(true)
        .custom_flags(no_ctty()?)
        .open("/dev/ptmx")
        .context("open a PTY")?;
    rustix::pty::grantpt(&file).context("grantpt")?;
    rustix::pty::unlockpt(&file).context("unlockpt")?;
    let name = rustix::pty::ptsname(&file, Vec::new()).context("ptsname")?;
    let name = PathBuf::from(OsString::from_vec(name.into_bytes()));
    let slave = File::options()
        .read(true)
        .write(true)
        .custom_flags(no_ctty()?)
        .open(&name)
        .with_context(|| format!("open {}", name.display()))?;
    let master = Master {
        file,
        name,
        took_writer: AtomicBool::new(false),
    };
    master.resize(size)?;
    Ok((master, slave))
}

/// A PTY's master, from [`open`].
pub(super) struct Master {
    file: File,
    name: PathBuf,
    took_writer: AtomicBool,
}

impl MasterPty for Master {
    fn resize(&self, size: PtySize) -> anyhow::Result<()> {
        rustix::termios::tcsetwinsize(
            &self.file,
            rustix::termios::Winsize {
                ws_row: size.rows,
                ws_col: size.cols,
                ws_xpixel: size.pixel_width,
                ws_ypixel: size.pixel_height,
            },
        )
        .context("size the PTY")
    }
    fn get_size(&self) -> anyhow::Result<PtySize> {
        let size = rustix::termios::tcgetwinsize(&self.file).context("the PTY's size")?;
        Ok(PtySize {
            rows: size.ws_row,
            cols: size.ws_col,
            pixel_width: size.ws_xpixel,
            pixel_height: size.ws_ypixel,
        })
    }
    fn try_clone_reader(&self) -> anyhow::Result<Box<dyn Read + Send>> {
        Ok(Box::new(Reader(self.file.try_clone()?)))
    }
    fn take_writer(&self) -> anyhow::Result<Box<dyn Write + Send>> {
        if self.took_writer.swap(true, Ordering::SeqCst) {
            bail!("a PTY's writer is taken once");
        }
        Ok(Box::new(Writer(self.file.try_clone()?)))
    }
    fn process_group_leader(&self) -> Option<libc::pid_t> {
        rustix::termios::tcgetpgrp(&self.file)
            .ok()
            .map(rustix::process::Pid::as_raw_nonzero)
            .map(std::num::NonZero::get)
    }
    fn as_raw_fd(&self) -> Option<RawFd> {
        Some(self.file.as_raw_fd())
    }
    fn tty_name(&self) -> Option<PathBuf> {
        Some(self.name.clone())
    }
}

/// The master's output. `EIO` is how a master says its slave has closed:
/// the end of the output, as portable-pty reads it.
struct Reader(File);

impl Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.0.read(buf) {
            Err(e) if e.raw_os_error() == Some(rustix::io::Errno::IO.raw_os_error()) => Ok(0),
            read => read,
        }
    }
}

/// The program's input. Dropped, it ends the input as portable-pty's did: a
/// newline, then the terminal's end-of-file character, which the line
/// discipline reads only at a line's start.
struct Writer(File);

impl Write for Writer {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        if let Ok(termios) = rustix::termios::tcgetattr(&self.0) {
            let eof = termios.special_codes[rustix::termios::SpecialCodeIndex::VEOF];
            if eof != 0 {
                let _ = self.0.write_all(&[b'\n', eof]);
            }
        }
    }
}

/// The user's entry in the password database, read with `getpwuid_r`.
fn user() -> Option<uzers::User> {
    uzers::get_user_by_uid(uzers::get_current_uid())
}

/// Whether `path` is a file this user may run.
fn runnable(path: &Path) -> bool {
    rustix::fs::access(path, Access::EXEC_OK).is_ok()
}

/// Start `argv` on the PTY whose slave is `slave`, in `cwd` (or `HOME` when
/// `cwd` isn't a directory), with spyc's environment and `env` over it.
pub(super) fn spawn(
    slave: &File,
    cwd: &Path,
    argv: &[String],
    env: &[(String, String)],
) -> anyhow::Result<std::process::Child> {
    use uzers::os::unix::UserExt;
    let program = argv.first().context("no program to start")?;
    let var = |key: &str| -> Option<OsString> {
        env.iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| OsString::from(v))
            .or_else(|| std::env::var_os(key))
    };
    let dir = if cwd.is_dir() {
        cwd.to_path_buf()
    } else {
        var("HOME")
            .map(PathBuf::from)
            .or_else(|| user().map(|u| u.home_dir().to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("/"))
    };
    let resolved = resolve(OsStr::new(program), &dir, var("PATH").as_deref())?;
    let mut cmd = std::process::Command::new(helper()?);
    cmd.args(helper_args(&resolved, program, &argv[1..]))
        .current_dir(&dir);
    if var("SHELL").is_none() {
        let shell = user()
            .map(|u| u.shell().to_path_buf())
            .filter(|s| runnable(s))
            .unwrap_or_else(|| PathBuf::from("/bin/sh"));
        cmd.env("SHELL", shell);
    }
    cmd.envs(env.iter().map(|(k, v)| (k, v)));
    cmd.stdin(slave.try_clone()?)
        .stdout(slave.try_clone()?)
        .stderr(slave.try_clone()?);
    #[cfg(test)]
    SPAWNS.fetch_add(1, Ordering::AcqRel);
    cmd.spawn().with_context(|| format!("start {program}"))
}

/// A program [`spawn`] started, as a pane's `Child`. Its end reads as its
/// exit code, or as `signal N` for the signal that killed it, as a jar
/// reports one: portable-pty's own conversion gives `strsignal`'s text and
/// an exit code of 1, which a tab then showed as `exited 1`.
#[derive(Debug)]
pub(super) struct Program(pub(super) std::process::Child);

/// `status` as a pane's `ExitStatus`, a signal as `signal N`.
fn end_of(status: std::process::ExitStatus) -> portable_pty::ExitStatus {
    use std::os::unix::process::ExitStatusExt;
    match (status.code(), status.signal()) {
        (Some(code), _) => portable_pty::ExitStatus::with_exit_code(code.unsigned_abs()),
        (None, Some(signal)) => portable_pty::ExitStatus::with_signal(&format!("signal {signal}")),
        (None, None) => portable_pty::ExitStatus::with_exit_code(1),
    }
}

impl portable_pty::ChildKiller for Program {
    fn kill(&mut self) -> io::Result<()> {
        portable_pty::ChildKiller::kill(&mut self.0)
    }
    fn clone_killer(&self) -> Box<dyn portable_pty::ChildKiller + Send + Sync> {
        portable_pty::ChildKiller::clone_killer(&self.0)
    }
}

impl portable_pty::Child for Program {
    fn try_wait(&mut self) -> io::Result<Option<portable_pty::ExitStatus>> {
        Ok(self.0.try_wait()?.map(end_of))
    }
    fn wait(&mut self) -> io::Result<portable_pty::ExitStatus> {
        self.0.wait().map(end_of)
    }
    fn process_id(&self) -> Option<u32> {
        Some(self.0.id())
    }
}

/// Where `exe` is, as portable-pty found it: a path with a directory part
/// as it stands, relative to `dir` when it starts `./` or `../`, and a bare
/// name on `path`, each of whose relative entries is relative to `dir`.
fn resolve(exe: &OsStr, dir: &Path, path: Option<&OsStr>) -> anyhow::Result<PathBuf> {
    let named = Path::new(exe);
    let check = |candidate: &Path| -> anyhow::Result<()> {
        if candidate.is_dir() {
            bail!("{} is a directory", candidate.display());
        }
        if !runnable(candidate) {
            if candidate.exists() {
                bail!("{} isn't executable", candidate.display());
            }
            bail!("{} doesn't exist", candidate.display());
        }
        Ok(())
    };
    if named.is_absolute() {
        check(named)?;
        return Ok(named.to_path_buf());
    }
    if named.starts_with(".") || named.starts_with("..") {
        let candidate = dir.join(named);
        check(&candidate)?;
        return Ok(candidate);
    }
    let path = path.context("no PATH to find the program on")?;
    std::env::split_paths(path)
        .map(|entry| dir.join(entry).join(named))
        .find(|candidate| !candidate.is_dir() && runnable(candidate))
        .with_context(|| format!("{} isn't on PATH", named.display()))
}

/// The arguments [`pty_child`] takes, in their frozen layout: `--pty-child
/// RESOLVED ARGV0 [ARGS…]`. A pane's program and the spyc that starts it can
/// be different builds only where the helper isn't the running image, but
/// the layout is never changed: [`pty_child`] reads it in the same order.
fn helper_args(resolved: &Path, argv0: &str, rest: &[String]) -> Vec<OsString> {
    [
        OsString::from(PTY_CHILD),
        resolved.as_os_str().to_owned(),
        OsString::from(argv0),
    ]
    .into_iter()
    .chain(rest.iter().map(OsString::from))
    .collect()
}

/// spyc's first argument when it runs as [`pty_child`].
pub const PTY_CHILD: &str = "--pty-child";

/// `spyc --pty-child PROGRAM ARGV0 [ARGS…]`, the frozen layout
/// [`helper_args`] builds, with the PTY's slave on standard
/// input, output and error: a session of its own, the PTY as its controlling
/// terminal, then `PROGRAM` in this process's place, as `ARGV0`.
pub fn pty_child(args: &[OsString]) -> anyhow::Result<()> {
    let [program, arg0, rest @ ..] = args else {
        bail!("{PTY_CHILD}: no program");
    };
    rustix::process::setsid().context("setsid")?;
    rustix::process::ioctl_tiocsctty(rustix::stdio::stdin()).context("TIOCSCTTY")?;
    let err = std::process::Command::new(program)
        .arg0(arg0)
        .args(rest)
        .exec();
    Err(anyhow::anyhow!("{}: {err}", Path::new(program).display()))
}

/// How long a program's start may take before its tab says it hasn't
/// started. A bound on the wait only: what the tab then says is what
/// [`watch_start`] finds.
const START_NOTICE_AFTER: std::time::Duration = if cfg!(test) {
    std::time::Duration::from_secs(2)
} else {
    std::time::Duration::from_secs(10)
};

/// What [`watch_start`] tells the loop of a start that stalled: a flag the
/// loop takes, and the wake that has it look.
#[derive(Default)]
pub struct StartStall {
    stalled: AtomicBool,
    wake: std::sync::Mutex<Option<super::PaneWake>>,
}

impl StartStall {
    /// Have `wake` called when the start is found stalled.
    pub fn set_wake(&self, wake: super::PaneWake) {
        *self
            .wake
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(wake);
    }

    /// Whether the start was found stalled since the last look.
    pub fn take(&self) -> bool {
        self.stalled.swap(false, Ordering::AcqRel)
    }

    /// The start is stalled: set the flag, and wake the loop to look.
    pub fn tell(&self) {
        self.stalled.store(true, Ordering::Release);
        let wake = self
            .wake
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(wake) = wake {
            wake();
        }
    }
}

/// What spyc says, in its own chrome (the flash and `:events`), of a
/// program whose start has stalled: never in the program's output, which
/// stays the program's alone.
pub fn stall_words() -> String {
    start_notice(START_NOTICE_AFTER.as_secs(), cfg!(target_os = "macos"))
        .trim()
        .trim_start_matches("[spyc] ")
        .to_string()
}

/// Tell `stall` when a program [`spawn`] started as `pid` still hasn't
/// started after [`START_NOTICE_AFTER`] and its tab hasn't closed
/// (`closed`). Its helper calls `setsid` before anything else, so a `pid`
/// that leads no session hasn't run any of it. On macOS that can be a new
/// executable's first run waiting on the system's check of it, which can
/// stall. Nothing is written to the program's PTY.
pub(super) fn watch_start(
    pid: u32,
    closed: std::sync::Arc<AtomicBool>,
    stall: std::sync::Arc<StartStall>,
) {
    let _ = std::thread::Builder::new()
        .name("pty-start-watch".into())
        .spawn(move || {
            std::thread::sleep(START_NOTICE_AFTER);
            if leads_its_session(pid) == Some(false) && !closed.load(Ordering::Acquire) {
                stall.tell();
            }
        });
}

/// Whether `pid` leads a session of its own: `None` when that can't be
/// told (no such process, or a session `getsid` gives as 0, a kernel
/// thread's or one outside this pid namespace's, as in a container).
fn leads_its_session(pid: u32) -> Option<bool> {
    let raw = i32::try_from(pid).ok().filter(|p| *p > 0)?;
    let sid = nix::unistd::getsid(Some(nix::unistd::Pid::from_raw(raw))).ok()?;
    session_led_by(raw, sid.as_raw())
}

/// Whether the session `sid` that `getsid` gave for `pid` is `pid`'s own;
/// `None` for 0, which names no session spyc can see.
const fn session_led_by(pid: i32, sid: i32) -> Option<bool> {
    if sid == 0 { None } else { Some(sid == pid) }
}

/// What a tab says when its program hasn't started after `secs`: what is
/// known, that spyc's helper hasn't run yet, and on macOS (`macos`) the
/// likely cause.
fn start_notice(secs: u64, macos: bool) -> String {
    let why = if macos {
        " macOS may still be checking spyc's binary before its first run."
    } else {
        ""
    };
    format!(
        "\r\n[spyc] This program hasn't started after {secs} s: spyc's helper, which \
         starts it ({PTY_CHILD} …), hasn't run yet.{why} spyc keeps waiting for it.\r\n"
    )
}

/// The binary [`spawn`] starts the program through: the spyc that is
/// running. On Linux `/proc/self/exe`, which is always the running image.
/// Elsewhere the image [`pin_running_image`] opened at startup, as [`pin`]
/// pinned it, so an install that replaces or removes spyc's file changes
/// nothing for the tabs this spyc starts.
#[cfg(not(test))]
fn helper() -> anyhow::Result<PathBuf> {
    not_while_held_back()?;
    if cfg!(target_os = "linux") {
        return Ok(PathBuf::from("/proc/self/exe"));
    }
    pinned_helper(
        &IMAGE,
        &PINNED,
        current_exe,
        || pin::dir(|key| std::env::var_os(key)),
        on_the_loop(),
    )
}

/// The thread spyc's loop runs on, which pinning never blocks.
static LOOP: std::sync::OnceLock<std::thread::ThreadId> = std::sync::OnceLock::new();

/// Note that this thread runs spyc's loop: a start on it never makes a pin.
pub fn mark_loop_thread() {
    let _ = LOOP.set(std::thread::current().id());
}

/// Whether this thread runs spyc's loop.
fn on_the_loop() -> bool {
    LOOP.get() == Some(&std::thread::current().id())
}

/// Whether a start can run through the pin now, without making one: on
/// Linux always; elsewhere once the pin stands and still is the image.
/// A tab's start that finds it can't goes off the loop, to a worker that
/// makes the pin ([`ensure_pinned`]) and then starts it.
#[cfg(not(test))]
pub fn pin_ready() -> bool {
    if held_back() {
        return false;
    }
    if cfg!(target_os = "linux") {
        return true;
    }
    ready(&PINNED).is_some()
}

/// Under test, a start's pin is made where it starts, as on a worker,
/// unless a test holds it back ([`hold_back_the_pin`]).
#[cfg(test)]
pub fn pin_ready() -> bool {
    !held_back()
}

/// Make the pin if it isn't there, on this thread, which must not be the
/// loop's: a worker's, before it starts a tab.
pub fn ensure_pinned() -> anyhow::Result<()> {
    wait_at_the_gate();
    release_the_pin();
    helper().map(drop)
}

/// Under test only: a gate the pin's worker waits at, so a test can close a
/// start while it waits ([`gate_the_pin`], [`open_the_pin_gate`]).
#[cfg(test)]
static GATE: (std::sync::Mutex<bool>, std::sync::Condvar) =
    (std::sync::Mutex::new(false), std::sync::Condvar::new());

/// Under test only: have the pin's worker wait until [`open_the_pin_gate`].
#[cfg(test)]
pub fn gate_the_pin() {
    *GATE
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = true;
}

/// Under test only: let the pin's worker go on.
#[cfg(test)]
pub fn open_the_pin_gate() {
    *GATE
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = false;
    GATE.1.notify_all();
}

/// Wait at the test's gate, while it's shut: 30 s only bounds the wait.
#[cfg(test)]
fn wait_at_the_gate() {
    let gate = GATE
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _ = GATE
        .1
        .wait_timeout_while(gate, std::time::Duration::from_secs(30), |shut| *shut);
}

/// Outside tests there is no gate.
#[cfg(not(test))]
const fn wait_at_the_gate() {}

/// Under test only: how many programs [`spawn`] has started.
#[cfg(test)]
static SPAWNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Under test only: how many programs [`spawn`] has started in this process.
#[cfg(test)]
pub fn spawns_so_far() -> usize {
    SPAWNS.load(Ordering::Acquire)
}

/// What a start on the loop says while the pin is being made, at startup or
/// again: only a start that didn't ask [`pin_ready`] first can meet it.
const PINNING_AGAIN: &str =
    "spyc's own binary isn't pinned yet, and is being pinned now; start this again in a moment";

/// Under test only: the pin held back, as one being made again is, until
/// a worker makes it ([`ensure_pinned`]). Tests drive a start's wait on it.
#[cfg(test)]
static HELD_BACK: AtomicBool = AtomicBool::new(false);

/// Under test only: hold spyc's pin back, as if it were being made again,
/// until a worker makes it. A start on the loop meanwhile finds it not
/// ready.
#[cfg(test)]
pub fn hold_back_the_pin() {
    HELD_BACK.store(true, Ordering::Release);
}

/// Whether the pin is held back ([`hold_back_the_pin`]).
#[cfg(test)]
fn held_back() -> bool {
    HELD_BACK.load(Ordering::Acquire)
}

/// Outside tests nothing holds the pin back.
#[cfg(not(test))]
const fn held_back() -> bool {
    false
}

/// The pin, held back, made: let it go.
#[cfg(test)]
fn release_the_pin() {
    HELD_BACK.store(false, Ordering::Release);
}

/// Outside tests nothing holds the pin back.
#[cfg(not(test))]
const fn release_the_pin() {}

/// On the loop, a pin held back is made on a thread of its own, and this
/// start fails at once, as for a pin being made again.
fn not_while_held_back() -> anyhow::Result<()> {
    if held_back() && on_the_loop() {
        let _ = std::thread::Builder::new()
            .name("pin-spyc-again".into())
            .spawn(release_the_pin);
        bail!(PINNING_AGAIN);
    }
    Ok(())
}

/// A value made once, or why it couldn't be.
type Once<T> = std::sync::OnceLock<Result<T, String>>;

/// The running image, opened at startup.
#[cfg(not(test))]
static IMAGE: Once<pin::Image> = Once::new();
/// The running image, pinned: the pin made last, if any.
#[cfg(not(test))]
static PINNED: Pin = Pin::new(None);

/// The pin made last.
type Pin = std::sync::Mutex<Option<pin::Pinned>>;

/// Open the running image now, before an install can replace its file, and
/// pin it on a thread of its own, so the first tab needn't wait for that.
/// Nothing to do on Linux.
#[cfg(not(test))]
pub fn pin_running_image() {
    if cfg!(target_os = "linux") {
        return;
    }
    let _ = IMAGE.get_or_init(|| open_image(current_exe));
    let _ = std::thread::Builder::new()
        .name("pin-spyc".into())
        .spawn(|| {
            let _ = helper();
        });
}

/// Under test, spyc's start is [`start_from_for_test`].
#[cfg(test)]
pub const fn pin_running_image() {}

/// The file spyc started from.
#[cfg(not(test))]
fn current_exe() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|e| e.to_string())
}

/// The pinned image's path: the image opened once (from `exe`), and the
/// pin still the file pinned. A pin not made yet, or gone or changed since,
/// is made (again) from the open image, in `dir`; only when that fails does
/// the start fail. On the loop (`on_loop`) nothing that can take a while is
/// done: a pin that isn't ready is made on a thread of its own, and this
/// start fails at once, saying so.
fn pinned_helper(
    image: &'static Once<pin::Image>,
    pinned: &'static Pin,
    exe: impl FnOnce() -> Result<PathBuf, String>,
    dir: impl FnOnce() -> Option<PathBuf>,
    on_loop: bool,
) -> anyhow::Result<PathBuf> {
    let image = image
        .get_or_init(|| open_image(exe))
        .as_ref()
        .map_err(|e| anyhow::Error::msg(e.clone()))?;
    if !on_loop {
        return pin_now(image, pinned, dir());
    }
    if let Some(path) = ready(pinned) {
        return Ok(path);
    }
    let dir = dir();
    let _ = std::thread::Builder::new()
        .name("pin-spyc-again".into())
        .spawn(move || {
            let _ = pin_now(image, pinned, dir);
        });
    anyhow::bail!(PINNING_AGAIN)
}

/// The pin's path when it stands and still is the image, without waiting
/// for a pin being made.
fn ready(pinned: &Pin) -> Option<PathBuf> {
    let path = |pin: &Option<pin::Pinned>| {
        pin.as_ref()
            .and_then(|p| p.path().ok().map(Path::to_path_buf))
    };
    match pinned.try_lock() {
        Ok(pin) => path(&pin),
        Err(std::sync::TryLockError::Poisoned(pin)) => path(&pin.into_inner()),
        Err(std::sync::TryLockError::WouldBlock) => None,
    }
}

/// The pin's path, made (again) from `image` in `dir` if it isn't there or
/// isn't the image: off the loop only, as it can take a while.
fn pin_now(image: &pin::Image, pinned: &Pin, dir: Option<PathBuf>) -> anyhow::Result<PathBuf> {
    let mut pinned = pinned
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(path) = pinned.as_ref().and_then(|p| p.path().ok()) {
        return Ok(path.to_path_buf());
    }
    let dir = dir.ok_or_else(|| {
        anyhow::Error::msg(unpinned(
            image.path(),
            "neither XDG_CACHE_HOME nor HOME names a cache",
        ))
    })?;
    let fresh =
        pin::pin(image, &dir).map_err(|e| anyhow::Error::msg(unpinned(image.path(), &e)))?;
    let path = fresh
        .path()
        .map(Path::to_path_buf)
        .map_err(|e| anyhow::Error::msg(unpinned(image.path(), &e)))?;
    *pinned = Some(fresh);
    drop(pinned);
    Ok(path)
}

/// Open the running image, from `exe`.
fn open_image(exe: impl FnOnce() -> Result<PathBuf, String>) -> Result<pin::Image, String> {
    let exe = exe().map_err(|e| unpinned(Path::new("spyc"), &e))?;
    pin::Image::open(&exe).map_err(|e| unpinned(&exe, &e))
}

/// What a tab says when spyc can't start its program through itself.
fn unpinned(exe: &Path, why: &str) -> String {
    format!(
        "spyc can't start this tab's program through its own binary at {} ({why}); \
         it may have been replaced or removed since spyc started: restart spyc",
        exe.display()
    )
}

/// Test-only: as if spyc had started from `exe`, with `cache` its cache
/// directory. Set in a process of its own: every start in the process uses it.
#[cfg(test)]
static STARTED_FROM: std::sync::Mutex<Option<(PathBuf, PathBuf)>> = std::sync::Mutex::new(None);

#[cfg(test)]
fn start_from_for_test(exe: &Path, cache: &Path) {
    *STARTED_FROM
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) =
        Some((exe.to_path_buf(), cache.to_path_buf()));
    // spyc pins its image as it starts.
    let _ = helper();
}

/// Under test, the running binary is the test harness, which has no
/// `--pty-child`: the spyc binary built beside it, as the jar's tests find
/// `spyc-jar`, or the one [`start_from_for_test`] names.
#[cfg(test)]
fn helper() -> anyhow::Result<PathBuf> {
    not_while_held_back()?;
    let started = STARTED_FROM
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    if let Some((exe, cache)) = started {
        static IMAGE_FOR_TEST: Once<pin::Image> = Once::new();
        static PINNED_FOR_TEST: Pin = Pin::new(None);
        return pinned_helper(
            &IMAGE_FOR_TEST,
            &PINNED_FOR_TEST,
            || Ok(exe),
            || Some(cache.join("spyc").join("self")),
            on_the_loop(),
        );
    }
    std::env::current_exe()
        .context("the test binary")?
        .ancestors()
        .skip(1)
        .map(|d| d.join("spyc"))
        .find(|p| p.is_file())
        .context("a built spyc beside the test binary: `cargo test --all-targets` builds it")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Set in the copy of the test binary that runs [`started_from_a_replaced_file`].
    const REPLACED: &str = "SPYC_TEST_PTY_HELPER_REPLACED";

    /// The spyc built beside the test binary.
    fn built_spyc() -> PathBuf {
        std::env::current_exe()
            .unwrap()
            .ancestors()
            .skip(1)
            .map(|d| d.join("spyc"))
            .find(|p| p.is_file())
            .expect("a built spyc beside the test binary")
    }

    /// The cache that the pin tests which start a tab through this build
    /// share, beside the built spyc. A pin of the built spyc there keeps its
    /// path from run to run, so macOS checks it once rather than in every
    /// test. A test that removes pins or spoils the directory has its own.
    fn shared_cache() -> PathBuf {
        built_spyc()
            .parent()
            .expect("the built spyc is in a directory")
            .join("pin-tests")
    }

    /// Set in the copy of the test binary that runs [`started_beside_another_build`]
    /// or [`started_after_the_pin_went`]: the directory it works in.
    const SHARED: &str = "SPYC_TEST_PTY_PIN_SHARED";

    /// The built spyc, as `path` too: a hard link where one can be made. A
    /// copy is a new executable, which macOS scans on its first run, one at
    /// a time across the system, so a copy of spyc held up other tests'
    /// new executables for seconds.
    fn spyc_at(path: &Path) {
        if std::fs::hard_link(built_spyc(), path).is_err() {
            std::fs::copy(built_spyc(), path).unwrap();
        }
    }

    /// Run `name` in a copy of the test binary with `REPLACED` set to `how`:
    /// what it printed, and whether it passed.
    fn in_a_process_of_its_own(name: &str, how: &str) -> (bool, String) {
        in_a_process_sharing(name, how, None)
    }

    /// [`in_a_process_of_its_own`], with `SHARED` set to `shared`.
    fn in_a_process_sharing(name: &str, how: &str, shared: Option<&Path>) -> (bool, String) {
        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
        if let Some(shared) = shared {
            cmd.env(SHARED, shared);
        }
        let out = cmd
            .args([
                "--exact",
                &format!("pane::native_pty::tests::{name}"),
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(REPLACED, how)
            .output()
            .unwrap();
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (said.contains("1 passed"), said)
    }

    /// Run by the two tests below in a process of its own: spyc "starts" from
    /// a copy of itself, the copy is replaced as an install replaces it (or is
    /// gone, for `missing`), and a tab's program starts after.
    #[test]
    #[ignore = "run in a process of its own: it sets where spyc started from"]
    fn started_from_a_replaced_file() {
        let Some(how) = std::env::var_os(REPLACED) else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let install = tmp.path().join("bin");
        let runtime = tmp.path().join("run");
        std::fs::create_dir_all(&install).unwrap();
        std::fs::create_dir_all(&runtime).unwrap();
        let exe = install.join("spyc");
        if how == "missing" {
            start_from_for_test(&exe, &runtime);
        } else {
            spyc_at(&exe);
            start_from_for_test(&exe, &shared_cache());
            // An install puts another file in its place by rename.
            let other = install.join("spyc.new");
            std::fs::write(&other, "#!/bin/sh\necho not-this-spyc\nexit 2\n").unwrap();
            std::fs::set_permissions(&other, std::os::unix::fs::PermissionsExt::from_mode(0o755))
                .unwrap();
            std::fs::rename(&other, &exe).unwrap();
        }
        start_a_tab();
    }

    /// Start a tab's `echo pinned-ok` and print what it said, or why it
    /// didn't start, with the evidence when it said nothing.
    fn start_a_tab() {
        match run_in_a_tab("echo pinned-ok", "pinned-ok\r\n") {
            Ok(ran) => {
                println!("program said: {:?}", ran.said);
                if !ran.evidence.is_empty() {
                    println!("{}", ran.evidence);
                }
            }
            Err(e) => println!("start failed: {e:#}"),
        }
    }

    /// What a program [`spawn`] started said, how it ended, and, when it
    /// didn't say what it was asked to, the evidence of why.
    struct Ran {
        said: String,
        status: Option<std::process::ExitStatus>,
        evidence: String,
    }

    /// How long a program's start may take before the evidence of a stall is
    /// taken: the helper's stack.
    const STALL_EVIDENCE_AFTER: std::time::Duration = std::time::Duration::from_secs(5);
    /// How long a program's start may take before the test ends it.
    const STALL_BOUND: std::time::Duration = std::time::Duration::from_secs(60);

    /// Start `/bin/sh -c "<command>; read line"` on a PTY of its own and read
    /// until it has said `until` (then give it its line and end of input,
    /// and read to the end: a session's leader ends only once its terminal's
    /// output is read), or ended. A program that hasn't said it by
    /// [`STALL_EVIDENCE_AFTER`] has its helper's stack taken (`sample`) while
    /// the helper hasn't run, which shows where it stands; one that still
    /// hasn't by [`STALL_BOUND`] is killed. When it didn't say it, the
    /// evidence also has what syspolicyd, amfid and the kernel logged from
    /// its start on.
    fn run_in_a_tab(command: &str, until: &str) -> anyhow::Result<Ran> {
        let (master, slave) = open(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })?;
        let argv = [
            "/bin/sh".to_string(),
            "-c".to_string(),
            format!("{command}; read line"),
        ];
        let since = std::time::SystemTime::now();
        let mut child = spawn(&slave, Path::new("/"), &argv, &[])?;
        drop(slave);
        let pid = child.id();
        let (done, watched) = std::sync::mpsc::channel::<()>();
        let watchdog = std::thread::spawn(move || watch_the_start(pid, &watched));
        let mut reader = master.try_clone_reader()?;
        let mut said = Vec::new();
        let mut buf = [0_u8; 256];
        while !String::from_utf8_lossy(&said).contains(until) {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => said.extend_from_slice(&buf[..n]),
            }
        }
        let _ = done.send(());
        drop(master.take_writer().map(|mut w| w.write_all(b"\n")));
        let _ = reader.read_to_end(&mut said);
        let status = child.wait().ok();
        let watched = watchdog.join().unwrap_or_default();
        let said = String::from_utf8_lossy(&said).into_owned();
        let evidence = if said.contains(until) {
            watched.evidence
        } else {
            keep_evidence(pid, &watched, &security_log(since))
        };
        Ok(Ran {
            said,
            status,
            evidence,
        })
    }

    /// What [`watch_the_start`] saw of a start that stalled.
    #[derive(Default)]
    struct Watched {
        /// Whether the helper had run by [`STALL_EVIDENCE_AFTER`] (the
        /// program led a session of its own); `None` when it wasn't looked at.
        helper_ran: Option<bool>,
        /// The program's stack then (`sample`).
        sample: String,
        /// All of it, as text.
        evidence: String,
    }

    /// The line that names a start's evidence, for a reader or a loop that
    /// counts failures. Only a start whose proof is whole (the helper not
    /// yet run, its stack at `_dyld_start`, and syspolicyd, amfid or
    /// XProtect logging around the exec) is an exec stall: macOS's checks
    /// holding spyc's binary, as on this Mac.
    const EXEC_STALL: &str = "EXEC-STALL-EVIDENCE:";
    /// The line for any other start that didn't say its line.
    const START_FAILURE: &str = "START-FAILURE-EVIDENCE:";

    /// Keep the evidence of a start that didn't say its line in a file of
    /// its own, and name it in the line [`EXEC_STALL`] or [`START_FAILURE`]
    /// begins: the evidence, that line first.
    fn keep_evidence(pid: u32, watched: &Watched, log: &str) -> String {
        let mut missing = Vec::new();
        if watched.helper_ran != Some(false) {
            missing.push("the helper not yet run");
        }
        if !watched.sample.contains("_dyld_start") {
            missing.push("a stack at _dyld_start");
        }
        if !log
            .lines()
            .any(|l| l.contains("syspolicyd[") || l.contains("amfid[") || l.contains("XProtect"))
        {
            missing.push("syspolicyd, amfid or XProtect lines around the exec");
        }
        let body = format!("{}\n{log}", watched.evidence);
        let dir = std::env::temp_dir().join("spyc-exec-stall-evidence");
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let path = dir.join(format!("{at}-{pid}.txt"));
        let kept = std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&path, &body));
        let named = match kept {
            Ok(()) => path.display().to_string(),
            Err(e) => format!("(not kept: {e})"),
        };
        let line = if missing.is_empty() {
            format!("{EXEC_STALL} {named}")
        } else {
            format!(
                "{START_FAILURE} {named} (not an exec stall's proof; missing: {})",
                missing.join(", ")
            )
        };
        format!("{line}\n{body}")
    }

    /// [`run_in_a_tab`]'s watchdog: whether the helper has run and its
    /// stack when the start stalls, and the kill at [`STALL_BOUND`].
    fn watch_the_start(pid: u32, done: &std::sync::mpsc::Receiver<()>) -> Watched {
        use std::fmt::Write as _;
        if done.recv_timeout(STALL_EVIDENCE_AFTER).is_ok() {
            return Watched::default();
        }
        let raw = i32::try_from(pid)
            .ok()
            .and_then(rustix::process::Pid::from_raw);
        let leads = leads_its_session(pid);
        let mut evidence = format!(
            "after {STALL_EVIDENCE_AFTER:?}, pid {pid} {}\n",
            match leads {
                Some(true) => "leads a session of its own (its helper has run)",
                Some(false) => "leads no session of its own (its helper hasn't run)",
                None => "has no session spyc can see (getsid)",
            },
        );
        let sample = shell(&format!(
            "sample {pid} 1 2>&1 | grep -E '^ +[0-9]+ ' | head -12"
        ));
        evidence.push_str(&sample);
        if done
            .recv_timeout(STALL_BOUND.saturating_sub(STALL_EVIDENCE_AFTER))
            .is_err()
            && let Some(p) = raw
        {
            let _ = writeln!(evidence, "no line by {STALL_BOUND:?}: pid {pid} killed");
            let _ = rustix::process::kill_process(p, rustix::process::Signal::KILL);
        }
        Watched {
            helper_ran: leads,
            sample,
            evidence,
        }
    }

    /// What syspolicyd, amfid, XProtect and the kernel's code signing logged
    /// since `since`.
    fn security_log(since: std::time::SystemTime) -> String {
        let secs = since
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs().saturating_sub(2));
        shell(&format!(
            "log show --style compact --start \"$(date -r {secs} '+%Y-%m-%d %H:%M:%S')\" \
             --predicate 'process == \"syspolicyd\" OR process == \"amfid\" OR process CONTAINS \"XProtect\" \
             OR (process == \"kernel\" AND (eventMessage CONTAINS[c] \"code sign\" OR eventMessage CONTAINS[c] \"AMFI\"))' \
             2>&1 | tail -40"
        ))
    }

    /// Only a start with the whole proof is named an exec stall; any other is
    /// a start failure, with what its proof is missing.
    #[test]
    fn only_a_start_with_the_whole_proof_is_an_exec_stall() {
        let stalled = Watched {
            helper_ran: Some(false),
            sample: "807 _dyld_start  (in dyld) + 0\n".into(),
            evidence: String::new(),
        };
        let log = "2026-11-29 21:36:09.489 Df syspolicyd[49534:1] GK performScan\n";
        let kept = keep_evidence(1, &stalled, log);
        assert!(kept.starts_with(EXEC_STALL), "{kept}");
        let ran = Watched {
            helper_ran: Some(true),
            ..stalled
        };
        let kept = keep_evidence(1, &ran, log);
        assert!(
            kept.starts_with(START_FAILURE) && kept.contains("the helper not yet run"),
            "{kept}"
        );
        let kept = keep_evidence(1, &Watched::default(), "");
        assert!(
            kept.starts_with(START_FAILURE)
                && kept.contains("_dyld_start")
                && kept.contains("syspolicyd"),
            "{kept}"
        );
    }

    /// What `script` printed, run by `/bin/sh`.
    fn shell(script: &str) -> String {
        std::process::Command::new("/bin/sh")
            .args(["-c", script])
            .stdin(std::process::Stdio::null())
            .output()
            .map_or_else(
                |e| format!("{script}: {e}\n"),
                |out| String::from_utf8_lossy(&out.stdout).into_owned(),
            )
    }

    /// Run by [`a_tab_never_starts_through_another_build_of_this_version`]
    /// in a process of its own: spyc "starts" from `SHARED/how`, pinning
    /// in [`shared_cache`], and a tab's program starts.
    #[test]
    #[ignore = "run in a process of its own: it sets where spyc started from"]
    fn started_beside_another_build() {
        let (Some(how), Some(shared)) = (std::env::var_os(REPLACED), std::env::var_os(SHARED))
        else {
            return;
        };
        let shared = PathBuf::from(shared);
        start_from_for_test(&shared.join(how), &shared_cache());
        start_a_tab();
    }

    /// Refuter round 3, R3-1: two builds of one version, one after the
    /// other, pinning in one directory. The second's tabs start through the
    /// second, never through what the first left there: `--version` names
    /// a commit, which two builds can share.
    #[test]
    fn a_tab_never_starts_through_another_build_of_this_version() {
        let tmp = tempfile::tempdir().unwrap();
        let first = tmp.path().join("first");
        std::fs::write(
            &first,
            format!(
                "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'spyc {}'; else echo another-build; fi\n",
                crate::VERSION
            ),
        )
        .unwrap();
        std::fs::set_permissions(&first, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        spyc_at(&tmp.path().join("second"));
        let (passed, said) =
            in_a_process_sharing("started_beside_another_build", "first", Some(tmp.path()));
        assert!(passed, "{said}");
        let (passed, said) =
            in_a_process_sharing("started_beside_another_build", "second", Some(tmp.path()));
        assert!(
            passed && said.contains("pinned-ok") && !said.contains("another-build"),
            "{said}"
        );
    }

    /// Run in a process of its own by the two tests below: spyc pins its
    /// image in `SHARED/pins`, every file there goes, as a cleaner of old
    /// files takes them, and a tab's program starts. With `REPLACED` set to
    /// `unpinnable`, every directory there is made group-writable too, so no
    /// pin can be made in it again.
    #[test]
    #[ignore = "run in a process of its own: it sets where spyc started from"]
    fn started_after_the_pin_went() {
        let (Some(how), Some(shared)) = (std::env::var_os(REPLACED), std::env::var_os(SHARED))
        else {
            return;
        };
        let shared = PathBuf::from(shared);
        let exe = shared.join("spyc");
        spyc_at(&exe);
        let pins = shared.join("pins");
        start_from_for_test(&exe, &pins);
        let mut dirs = vec![pins];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.symlink_metadata().unwrap().is_dir() {
                    if how == "unpinnable" {
                        std::fs::set_permissions(
                            &path,
                            std::os::unix::fs::PermissionsExt::from_mode(0o770),
                        )
                        .unwrap();
                    }
                    dirs.push(path);
                } else {
                    std::fs::remove_file(&path).unwrap();
                }
            }
        }
        start_a_tab();
    }

    /// Refuter round 3, R3-1: a pin that has gone since spyc made it, and
    /// can't be made again, leaves the tab saying to restart spyc, not a bare
    /// "not found".
    #[test]
    fn a_tab_whose_pin_went_and_cant_be_made_again_says_to_restart_spyc() {
        let tmp = tempfile::tempdir().unwrap();
        let (passed, said) =
            in_a_process_sharing("started_after_the_pin_went", "unpinnable", Some(tmp.path()));
        assert!(
            passed && said.contains("start failed") && said.contains("restart spyc"),
            "{said}"
        );
    }

    /// Refuter round 4: a pin that has gone since spyc made it is made again
    /// from the image spyc holds open, and the tab starts.
    #[test]
    fn a_tab_whose_pin_went_starts_through_a_new_pin() {
        let tmp = tempfile::tempdir().unwrap();
        let (passed, said) =
            in_a_process_sharing("started_after_the_pin_went", "gone", Some(tmp.path()));
        assert!(passed && said.contains("pinned-ok"), "{said}");
    }

    /// Run by [`a_tab_whose_start_stalls_says_so`] in a process of its own:
    /// spyc "starts" from a file that never gets as far as leading a
    /// session, as a helper whose exec macOS holds before its first
    /// instruction does, and a tab starts. Prints whether the start was
    /// told stalled within 15 s, a bound that only bounds the wait.
    #[test]
    #[ignore = "run in a process of its own: it sets where spyc started from"]
    fn started_through_a_helper_that_stalls() {
        use crate::pane::pty_host::{PtyEvent, PtyHost, PtySpec};
        let Some(shared) = std::env::var_os(SHARED) else {
            return;
        };
        let shared = PathBuf::from(shared);
        let exe = shared.join("stalls");
        std::fs::write(&exe, "#!/bin/sh\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&exe, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        start_from_for_test(&exe, &shared.join("pins"));
        let mut host = PtyHost::spawn(PtySpec {
            command: "echo started",
            rows: 24,
            cols: 80,
            cwd: Path::new("/"),
            env: &[],
            project_env: &[],
            term: "dumb",
            nudge_winch: false,
            debug_dump: false,
            exec_replace: false,
            capture_launch_env: false,
            jar: None,
            record: None,
        })
        .unwrap();
        let events = host.event_rx.take().unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let mut told = false;
        while !told && std::time::Instant::now() < until {
            if matches!(
                events.recv_timeout(std::time::Duration::from_millis(100)),
                Ok(PtyEvent::Closed)
            ) {
                break;
            }
            told = host.take_start_stall();
        }
        host.shutdown(std::time::Duration::from_millis(500));
        println!("the start was told stalled: {told}");
    }

    /// Run by [`a_stalled_starts_notice_stays_out_of_its_output`] in a
    /// process of its own: spyc "starts" from a file that never gets as far
    /// as leading a session, and ends 6 s later; the program's output is
    /// read to its end and printed.
    #[test]
    #[ignore = "run in a process of its own: it sets where spyc started from"]
    fn started_through_a_helper_that_stalls_then_ends() {
        use crate::pane::pty_host::{PtyEvent, PtyHost, PtySpec};
        let Some(shared) = std::env::var_os(SHARED) else {
            return;
        };
        let shared = PathBuf::from(shared);
        let exe = shared.join("stalls");
        std::fs::write(&exe, "#!/bin/sh\nexec sleep 6\n").unwrap();
        std::fs::set_permissions(&exe, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        start_from_for_test(&exe, &shared.join("pins"));
        let mut host = PtyHost::spawn(PtySpec {
            command: "echo started",
            rows: 24,
            cols: 80,
            cwd: Path::new("/"),
            env: &[],
            project_env: &[],
            term: "dumb",
            nudge_winch: false,
            debug_dump: false,
            exec_replace: false,
            capture_launch_env: false,
            jar: None,
            record: None,
        })
        .unwrap();
        let events = host.event_rx.take().unwrap();
        let mut said = String::new();
        // 30 s only bounds the wait: the stand-in ends at 6 s.
        while let Ok(PtyEvent::Bytes(bytes)) =
            events.recv_timeout(std::time::Duration::from_secs(30))
        {
            said.push_str(&String::from_utf8_lossy(&bytes));
        }
        host.shutdown(std::time::Duration::from_millis(500));
        println!("the program's output: {said:?}");
    }

    /// Refuter round 5, F1: what spyc says of a stalled start is spyc's,
    /// not the program's: none of it lands in the program's output (a
    /// capture's or a task's), which would also count as the program having
    /// written something.
    #[test]
    fn a_stalled_starts_notice_stays_out_of_its_output() {
        let tmp = tempfile::tempdir().unwrap();
        let (passed, said) = in_a_process_sharing(
            "started_through_a_helper_that_stalls_then_ends",
            "stalls",
            Some(tmp.path()),
        );
        assert!(
            passed && said.contains("the program's output:") && !said.contains("hasn't started"),
            "{said}"
        );
    }

    /// A tab whose program's start stalls before spyc's helper runs (macOS
    /// holding the exec at its first instruction, say) has the loop told, so
    /// spyc says so in its own chrome rather than leaving the tab blank.
    #[test]
    fn a_tab_whose_start_stalls_says_so() {
        let tmp = tempfile::tempdir().unwrap();
        let (passed, said) = in_a_process_sharing(
            "started_through_a_helper_that_stalls",
            "stalls",
            Some(tmp.path()),
        );
        assert!(passed && said.contains("told stalled: true"), "{said}");
    }

    /// What the loop says of a stalled start is the notice's words, without
    /// the PTY's line breaks or a `[spyc]` tag.
    #[test]
    fn the_stall_words_are_the_notices() {
        let words = stall_words();
        assert!(words.starts_with("This program hasn't started"), "{words}");
        assert!(!words.contains('\r') && !words.contains('\n'), "{words:?}");
    }

    /// A program that has started, then says nothing for longer than
    /// [`START_NOTICE_AFTER`], isn't told stalled: only a helper that hasn't
    /// run is. The watch looks no sooner than the bound after `before`, so a
    /// program whose first line was read sooner had run its helper by then.
    /// One whose line came later (a first run's check can outlast the bound)
    /// may have been told so, truly.
    #[test]
    fn a_quiet_program_that_started_gets_no_notice() {
        use crate::pane::pty_host::{PtyEvent, PtyHost, PtySpec};
        let quiet = format!(
            "echo quiet-begins; sleep {}; echo done",
            START_NOTICE_AFTER.as_secs() + 1
        );
        let before = std::time::Instant::now();
        let mut host = PtyHost::spawn(PtySpec {
            command: &quiet,
            rows: 24,
            cols: 80,
            cwd: Path::new("/"),
            env: &[],
            project_env: &[],
            term: "dumb",
            nudge_winch: false,
            debug_dump: false,
            exec_replace: false,
            capture_launch_env: false,
            jar: None,
            record: None,
        })
        .unwrap();
        let events = host.event_rx.take().unwrap();
        let mut said = String::new();
        let mut began = None;
        while let Ok(PtyEvent::Bytes(bytes)) = events.recv() {
            said.push_str(&String::from_utf8_lossy(&bytes));
            if began.is_none() && said.contains("quiet-begins") {
                began = Some(std::time::Instant::now());
            }
        }
        let told = host.take_start_stall();
        host.shutdown(std::time::Duration::from_millis(500));
        let ran_before_the_watch_looked = began.is_some_and(|at| at < before + START_NOTICE_AFTER);
        assert!(said.contains("done") && began.is_some(), "{said:?}");
        assert!(
            !(told && ran_before_the_watch_looked),
            "a program that had started was told stalled: {said:?}"
        );
    }

    /// A session `getsid` gives as 0 (a kernel thread's, or one outside this
    /// pid namespace's) names none: whether the program leads its own can't
    /// be told, and no stall is concluded from it.
    #[test]
    fn a_session_given_as_0_tells_nothing() {
        assert_eq!(session_led_by(5, 0), None);
        assert_eq!(session_led_by(5, 5), Some(true));
        assert_eq!(session_led_by(5, 1), Some(false));
        assert_eq!(leads_its_session(0), None);
        assert_eq!(leads_its_session(u32::MAX), None);
        assert!(leads_its_session(std::process::id()).is_some());
    }

    /// The stall notice says what spyc knows, that the helper hasn't run, and
    /// names macOS's check only on macOS.
    #[test]
    fn the_start_notice_names_macos_only_there() {
        let mac = start_notice(10, true);
        let other = start_notice(10, false);
        for said in [&mac, &other] {
            assert!(said.contains("hasn't started after 10 s"), "{said}");
            assert!(
                said.contains("helper") && said.contains("hasn't run yet"),
                "{said}"
            );
        }
        assert!(mac.contains("macOS"), "{mac}");
        assert!(!other.contains("macOS"), "{other}");
    }

    /// On the loop, a pin that has gone isn't made there: the start fails at
    /// once, saying so, and a thread of its own makes the pin again, which a
    /// later start on the loop then runs through.
    #[test]
    fn a_pin_that_went_is_made_again_off_the_loop() {
        static IMAGE: Once<pin::Image> = Once::new();
        static PINNED: Pin = Pin::new(None);
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("spyc");
        std::fs::write(&exe, "build-a").unwrap();
        let dir = tmp.path().join("pins");
        let first = pinned_helper(
            &IMAGE,
            &PINNED,
            || Ok(exe.clone()),
            || Some(dir.clone()),
            false,
        )
        .expect("a first pin, off the loop");
        std::fs::remove_file(&first).unwrap();
        let on_the_loop = pinned_helper(
            &IMAGE,
            &PINNED,
            || Ok(exe.clone()),
            || Some(dir.clone()),
            true,
        );
        let said = format!("{:#}", on_the_loop.expect_err("no pin is made on the loop"));
        assert!(said.contains("isn't pinned yet"), "{said}");
        // 10 s only bounds the wait for the thread that pins again.
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let again = loop {
            let tried = pinned_helper(
                &IMAGE,
                &PINNED,
                || Ok(exe.clone()),
                || Some(dir.clone()),
                true,
            );
            if tried.is_ok() || std::time::Instant::now() > until {
                break tried;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        let again = again.expect("the pin, made again off the loop");
        assert_eq!(std::fs::read_to_string(again).unwrap(), "build-a");
    }

    /// The helper's argument layout is frozen: `--pty-child RESOLVED ARGV0
    /// [ARGS…]`, which [`pty_child`] reads.
    #[test]
    fn the_pty_child_argument_layout_is_frozen() {
        let args = helper_args(
            Path::new("/bin/sh"),
            "sh",
            &["-c".to_string(), "echo x".to_string()],
        );
        assert_eq!(
            args,
            ["--pty-child", "/bin/sh", "sh", "-c", "echo x"].map(OsString::from)
        );
    }

    /// #1334's helper across versions: a tab's program starts through the
    /// spyc that is running, even once an install has replaced the file it
    /// started from.
    #[test]
    fn a_tabs_program_starts_once_spycs_file_is_replaced() {
        let (passed, said) = in_a_process_of_its_own("started_from_a_replaced_file", "replaced");
        assert!(passed && said.contains("pinned-ok"), "{said}");
    }

    /// When spyc can't start a tab's program through itself, the tab says
    /// why and what to do.
    #[test]
    fn a_tab_whose_helper_cant_run_says_why() {
        let (passed, said) = in_a_process_of_its_own("started_from_a_replaced_file", "missing");
        assert!(
            passed && said.contains("start failed") && said.contains("restart spyc"),
            "{said}"
        );
    }

    /// The program leads a session of its own with the PTY as its controlling
    /// terminal, as portable-pty's start made it: only such a process can
    /// open `/dev/tty`, and its group is the terminal's foreground group.
    #[test]
    fn a_program_started_here_has_the_pty_as_its_terminal() {
        let ran = run_in_a_tab("exec 3</dev/tty && echo has-a-terminal", "has-a-terminal").unwrap();
        assert!(
            ran.status.is_some_and(|s| s.success()) && ran.said.contains("has-a-terminal"),
            "{:?}: {:?}\n{}",
            ran.status,
            ran.said,
            ran.evidence
        );
    }

    /// A program found on `PATH` starts, and one that isn't anywhere is an
    /// error naming it, before anything runs.
    #[test]
    fn a_program_is_found_on_path_or_refused() {
        let path = OsStr::new("/usr/bin:/bin");
        assert!(resolve(OsStr::new("sh"), Path::new("/"), Some(path)).is_ok());
        let err = resolve(
            OsStr::new("no-such-program-here"),
            Path::new("/"),
            Some(path),
        )
        .unwrap_err();
        assert!(
            format!("{err:#}").contains("no-such-program-here"),
            "{err:#}"
        );
    }
}
