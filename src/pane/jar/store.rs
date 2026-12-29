//! spyc's store of jar binaries (`JAR_PROTOCOL.md`, decision L): every jar
//! starts from an entry here, `<state>/jar-bin/<version>-<hash>/spyc-jar`,
//! never from the `spyc-jar` beside spyc, which an install may replace while
//! spyc runs. `<hash>` is the first 12 hex digits of the binary's SHA-256, so
//! two builds of one version differ, and `ps` shows which version a jar runs.
//!
//! At spyc's start a worker off the loop copies the `spyc-jar` beside spyc in,
//! hashing as it writes and writing the entry whole, then runs the copy once
//! as `spyc-jar build-info`. That checks the copy is this build's, not one a
//! package upgrade landed meanwhile, and pays a new file's first run (about
//! 263 ms on macOS, and seconds behind other new executables) away from any
//! pane. The first jar waits for it, however long it runs (#1926): the loop
//! says so after a minute (`app::pane_starts`), and a quit ends the wait
//! ([`give_up`]). An entry
//! that exists already is hashed again, never rewritten, and only run when it
//! is this user's own file that no one else can write and not a link. The directory holds
//! `spyc_jar::store::MARKER`, which is how a jar knows it runs from a store.
//!
//! Then a sweep, which nothing waits on: an entry goes only when no live jar
//! reports it as its `build`, it isn't this spyc's, no running spyc holds it,
//! and it has gone a day untouched; when any live jar won't describe itself
//! (one mid-upgrade, say), nothing goes. A spyc holds the entry it starts
//! jars from for its life, a shared lock on the entry's `held` file, so a
//! long-lived session's spyc of another build keeps its entry with no jar
//! running and however long since it was touched.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, bail};
use sha2::{Digest, Sha256};
use spyc_jar::store::{ENTRY_FILE, MARKER};

use super::not_started;

/// What the jars this session start from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Binary {
    /// An entry of the store, checked.
    Entry(PathBuf),
    /// The `spyc-jar` beside spyc, which runs as this build: the store
    /// couldn't hold a copy that runs (a state directory mounted `noexec`,
    /// say).
    Beside(PathBuf, String),
    /// No usable jar: the `spyc-jar` beside spyc is missing, can't run, or
    /// isn't this build's.
    None(String),
    /// None this machine has the means to run now: it is out of processes, open
    /// files or room on disk.
    Short(String),
}

/// The build a `spyc-jar` must say it is, as `build-info` prints it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Build<'a> {
    pub commit: &'a str,
    pub built: &'a str,
}

impl Binary {
    /// Whether to look again when another jar is asked for: there was none,
    /// or what there was is gone.
    fn worth_another_look(&self) -> bool {
        match self {
            Self::Entry(at) | Self::Beside(at, _) => !at.is_file(),
            Self::None(_) | Self::Short(_) => true,
        }
    }
}

impl Build<'_> {
    /// Whether `build-info` said this build: its commit, then its time.
    fn said_by(&self, (commit, built): &(String, String)) -> bool {
        commit == self.commit && built == self.built
    }
}

/// This spyc's build.
pub const OURS: Build<'static> = Build {
    commit: env!("SPYC_GIT_SHA"),
    built: env!("SPYC_BUILD_TIME"),
};

/// The file in an entry a running spyc holds a shared lock on, for its life:
/// a sweep leaves an entry whose `held` it can't lock alone.
pub const HELD_FILE: &str = "held";

/// The entry this spyc holds, kept open for its life, or until another takes
/// its place.
static HOLDING: Mutex<Option<std::fs::File>> = Mutex::new(None);

/// Hold the entry directory `dir` for this spyc's life: a shared lock on its
/// [`HELD_FILE`], released only when the process ends. `None` when the file
/// can't be made or locked, and the entry is protected by its age alone.
pub(super) fn hold(dir: &Path) -> Option<std::fs::File> {
    let file =
        crate::state::private::open_file(&dir.join(HELD_FILE), rustix::fs::OFlags::APPEND).ok()?;
    rustix::fs::flock(&file, rustix::fs::FlockOperation::LockShared).ok()?;
    Some(file)
}

/// Whether a running spyc may hold the entry directory `dir`: its
/// [`HELD_FILE`] can't be locked alone. One with no such file is held by
/// nobody. One that is a link, or isn't this user's own
/// (`state::private::open_read`), is never opened, and counts as held: the
/// sweep leaves what it can't account for. The lock, when taken, is let go
/// on return.
fn held_by_a_spyc(dir: &Path) -> bool {
    use rustix::fs::{FlockOperation, flock};
    let file = match crate::state::private::open_read(&dir.join(HELD_FILE)) {
        Ok(file) => file,
        Err(e) => return e.kind() != std::io::ErrorKind::NotFound,
    };
    let held = flock(&file, FlockOperation::NonBlockingLockExclusive).is_err();
    // Let go on every copy of the descriptor: a child forked meanwhile has
    // one until its exec, and would hold the lock that long.
    let _ = flock(&file, FlockOperation::Unlock);
    held
}

/// How long an entry may go untouched before a sweep may take it.
pub const UNTOUCHED: Duration = Duration::from_hours(24);
/// How often a running `build-info` is looked at. No clock ends the wait for
/// it (#1926): macOS scans a new executable before its first run, one at a
/// time, so a fresh entry's first run waits behind every new executable
/// started meanwhile: 72 at once took up to 15.8 s. A binary that can't run
/// fails at once.
const BUILD_INFO_POLL: Duration = Duration::from_millis(5);
/// How often [`Look::binary_while`] asks whether to wait on.
const BINARY_POLL: Duration = Duration::from_millis(50);

/// Copy `source` into the store at `root`, check it, and say what jars start
/// from: the entry, or `source` when the store can't hold a copy that runs,
/// or nothing when `source` is missing, can't run or isn't `build`'s.
/// A copy slow to run is waited for while it runs and `wanted` says so.
pub(super) fn install_while(
    root: &Path,
    source: &Path,
    build: Build,
    wanted: &dyn Fn() -> bool,
) -> Binary {
    let entry = match put(root, source) {
        Ok(entry) => entry,
        Err(e) => return beside(source, build, &e, wanted),
    };
    match says_its_build(&entry, wanted) {
        Ok(said) if build.said_by(&said) => Binary::Entry(entry),
        Ok(said) => Binary::None(another_build(source, &said, build)),
        Err(e) => beside(source, build, &e, wanted),
    }
}

/// [`install_while`] for as long as it takes.
#[cfg(test)]
pub fn install(root: &Path, source: &Path, build: Build) -> Binary {
    install_while(root, source, build, &|| true)
}

/// `source` itself, when the store has no copy that runs (`copy`): only if it
/// runs as `build`.
fn beside(source: &Path, build: Build, copy: &anyhow::Error, wanted: &dyn Fn() -> bool) -> Binary {
    if !source.is_file() {
        return Binary::None(format!("there is no {}", source.display()));
    }
    match says_its_build(source, wanted) {
        Ok(said) if build.said_by(&said) => {
            Binary::Beside(source.to_path_buf(), format!("{copy:#}"))
        }
        Ok(said) => Binary::None(another_build(source, &said, build)),
        Err(e) if [&e, copy].into_iter().any(not_started::out_of_means) => Binary::Short(format!(
            "{} can't run ({e:#}), nor a copy of it ({copy:#})",
            source.display()
        )),
        Err(e) => Binary::None(format!("{} can't run ({e:#})", source.display())),
    }
}

fn another_build(source: &Path, (commit, built): &(String, String), build: Build) -> String {
    format!(
        "{} is another build ({commit} {built}, not {} {}): if spyc was upgraded since it started, start it again",
        source.display(),
        build.commit,
        build.built
    )
}

/// The store's entry for `source`, written whole if it isn't there yet.
fn put(root: &Path, source: &Path) -> anyhow::Result<PathBuf> {
    crate::state::private::make_dir(root).with_context(|| format!("create {}", root.display()))?;
    let marker = root.join(MARKER);
    if crate::state::private::look(&marker).is_err() {
        crate::state::private::write(&marker, b"")
            .with_context(|| format!("write {}", marker.display()))?;
    }
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let incoming = root.join(format!(".incoming.{}.{nanos:x}", std::process::id()));
    // Written while no test's thread forks (`crate::fork_lock`).
    let hash = crate::fork_lock::writing(|| -> anyhow::Result<String> {
        let mut from =
            std::fs::File::open(source).with_context(|| format!("open {}", source.display()))?;
        let mut to = crate::state::private::open_executable(&incoming, rustix::fs::OFlags::EXCL)
            .with_context(|| format!("create {}", incoming.display()))?;
        let hash = copy_hashing(&mut from, &mut to)?;
        to.sync_all()?;
        Ok(hash)
    });
    let hash = match hash {
        Ok(h) => h,
        Err(e) => {
            let _ = crate::state::private::remove(&incoming);
            return Err(e);
        }
    };
    let dir = root.join(entry_name(&hash));
    let file = dir.join(ENTRY_FILE);
    if crate::state::private::look(&file).is_ok() {
        let _ = crate::state::private::remove(&incoming);
        // The entry is run once its hash holds: never one that is a link, is
        // another user's, or another user could have written.
        let again = copy_hashing(
            &mut crate::state::private::open_read(&file)
                .with_context(|| format!("open {}", file.display()))?,
            &mut std::io::sink(),
        )?;
        if again != hash {
            bail!("{} isn't the binary its name says", file.display());
        }
        touch(&dir);
        return Ok(file);
    }
    let placed = (|| -> anyhow::Result<()> {
        crate::state::private::make_dir(&dir)
            .with_context(|| format!("create {}", dir.display()))?;
        crate::state::private::rename(&incoming, &file)
            .with_context(|| format!("rename into {}", file.display()))?;
        if let Ok(d) = crate::state::private::dir_fd(&dir, false) {
            let _ = rustix::fs::fsync(&d);
        }
        Ok(())
    })();
    if let Err(e) = placed {
        let _ = crate::state::private::remove(&incoming);
        return Err(e);
    }
    Ok(file)
}

/// The entry of a binary whose SHA-256 is `sha256`, in hex: the jar's
/// version and the hash's first 12 digits.
pub fn entry_name(sha256: &str) -> String {
    format!(
        "{}-{}",
        spyc_jar::PACKAGE_VERSION,
        sha256.get(..12).unwrap_or(sha256)
    )
}

/// The SHA-256 of what `from` holds from where it is, in hex: of a whole
/// file, the hash an entry's name takes its digits from.
pub fn sha256(from: &mut impl Read) -> anyhow::Result<String> {
    copy_hashing(from, &mut std::io::sink())
}

/// Copy `from` to `to`, returning the SHA-256 of what went, in hex.
fn copy_hashing(from: &mut impl Read, to: &mut impl Write) -> anyhow::Result<String> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = from.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        to.write_all(&buf[..n])?;
    }
    to.flush()?;
    Ok(hasher.finalize().iter().fold(String::new(), |mut s, b| {
        use std::fmt::Write as _;
        let _ = write!(s, "{b:02x}");
        s
    }))
}

/// The most of `build-info`'s answer read: two short lines.
const BUILD_INFO_MAX: u64 = 4096;

/// [`says_its_build`] for as long as it takes.
#[cfg(test)]
pub(super) fn build_info(binary: &Path) -> anyhow::Result<(String, String)> {
    says_its_build(binary, &|| true)
}

/// What `binary build-info` says it is: its commit and build time. Waited for
/// while it runs, unless `wanted` says no more: then it is killed, and not
/// waited for, since macOS's scan may hold it from ending.
fn says_its_build(binary: &Path, wanted: &dyn Fn() -> bool) -> anyhow::Result<(String, String)> {
    anyhow::ensure!(wanted(), "{} isn't wanted any more", binary.display());
    // A file, never a pipe: a pipe's end could wait on a child another
    // thread spawned (`crate::child_io`).
    let (mut said, theirs) = crate::child_io::output().context("a file for build-info")?;
    // A copy just written into the store can be busy a moment (#1891).
    let mut child = crate::child_io::retry_text_busy(|| {
        let mut command = std::process::Command::new(crate::state::private::run_path(binary)?);
        command
            .arg("build-info")
            .stdin(std::process::Stdio::null())
            .stdout(theirs.try_clone()?)
            .stderr(std::process::Stdio::null());
        crate::fork_lock::forking(|| command.spawn())
    })
    .with_context(|| format!("run {}", binary.display()))?;
    drop(theirs);
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if !wanted() {
            let _ = child.kill();
            bail!("{} build-info was ended, not wanted", binary.display());
        }
        std::thread::sleep(BUILD_INFO_POLL);
    };
    let out = String::from_utf8_lossy_owned(
        crate::child_io::written(&mut said, BUILD_INFO_MAX).context("read build-info")?,
    );
    if !status.success() {
        bail!("{} build-info failed: {status}", binary.display());
    }
    let mut lines = out.lines();
    Ok((
        lines.next().unwrap_or_default().to_string(),
        lines.next().unwrap_or_default().to_string(),
    ))
}

/// Mark the entry directory `dir` as just used, for the sweep, through its
/// folder's handle (`crate::state::private::touch`).
pub fn touch(dir: &Path) {
    let _ = crate::state::private::touch(dir);
}

/// Remove the entries of the store at `root` that no live jar in `sockets`
/// reports, that aren't `ours`, that no running spyc holds, that no jar
/// holds, and that have gone `untouched` long; touch the ones a live jar
/// reports. Nothing goes when a live jar won't say what it runs. The copies
/// an upgrade made in `jar-bin`, beside the pane jars' sockets and the
/// sessions', are swept alike, when that folder is a private one: a copy a
/// jar keeps after a busy upgrade is locked, and stays. Returns the entries
/// removed.
pub fn sweep(root: &Path, sockets: &Path, ours: &Path, untouched: Duration) -> Vec<PathBuf> {
    let sessions = sockets
        .parent()
        .map(|base| super::place::sessions_dir(&[base.to_path_buf()]));
    let jars: Vec<PathBuf> = std::iter::once(sockets.to_path_buf())
        .chain(sessions)
        .collect();
    let mut reported = std::collections::HashSet::new();
    // A jar in either folder that won't say what it runs (a session's
    // too) leaves everything: it may run from any entry or copy.
    for dir in jars.iter().filter(|d| d.symlink_metadata().is_ok()) {
        let Some(builds) = reported_builds(dir) else {
            return Vec::new();
        };
        reported.extend(builds);
    }
    let mut removed = sweep_entries(root, &reported, ours, untouched);
    for dir in &jars {
        let copies = dir.join(spyc_jar::store::COPIES);
        if spyc_jar::store::private_dir(&copies).is_ok() {
            removed.extend(sweep_entries(&copies, &reported, ours, untouched));
        }
    }
    removed
}

/// The entry `dir` locked alone, when no jar holds it: a jar holds the
/// copy it keeps (`spyc_jar::store::CopyLock`). `None` when it is held,
/// or can't be opened to tell.
fn lock_alone(dir: &Path) -> Option<std::os::fd::OwnedFd> {
    use rustix::fs::{FlockOperation, Mode, OFlags, flock};
    let fd = rustix::fs::open(
        dir,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .ok()?;
    flock(&fd, FlockOperation::NonBlockingLockExclusive).ok()?;
    Some(fd)
}

/// [`sweep`]'s part for one folder of entries, `root`: those `reported`
/// are touched, and old ones nobody runs or holds, spyc or jar, go.
fn sweep_entries(
    root: &Path,
    reported: &std::collections::HashSet<String>,
    ours: &Path,
    untouched: Duration,
) -> Vec<PathBuf> {
    // Listed and removed through the folder's handle, walked down from the
    // root spyc's start checked when it is under it (`crate::state::private`).
    let Ok(entries) = crate::state::private::list(root) else {
        return Vec::new();
    };
    let mut removed = Vec::new();
    for entry in entries {
        let name = entry.name.to_string_lossy().into_owned();
        // A copy a jar was making when it was killed keeps its hidden
        // name: it goes like any other, old and lockable alone.
        let making = name.starts_with('.') && name.ends_with(".making");
        if (name.starts_with('.') && !making) || !entry.is_dir() {
            continue;
        }
        let dir = entry.path.clone();
        if reported.contains(&name) {
            touch(&dir);
            continue;
        }
        let old = entry.modified().elapsed().is_ok_and(|age| age >= untouched);
        if !old || ours.parent() == Some(dir.as_path()) || held_by_a_spyc(&dir) {
            continue;
        }
        // Removed under the lock: no jar can take it meanwhile. Let go on
        // every copy of the descriptor, as a probe's is.
        let Some(lock) = lock_alone(&dir) else {
            continue;
        };
        if crate::state::private::remove_tree(&dir).is_ok() {
            removed.push(dir);
        }
        let _ = rustix::fs::flock(&lock, rustix::fs::FlockOperation::Unlock);
    }
    removed
}

/// The `build` every live jar in `sockets` reports; `None` when one that
/// answers a connection won't describe itself.
fn reported_builds(sockets: &Path) -> Option<std::collections::HashSet<String>> {
    let mut builds = std::collections::HashSet::new();
    // A directory this user can't trust may hold any jar's socket: none of
    // its builds can be named.
    let socks = super::place::sockets_in(sockets).ok()?;
    for sock in socks {
        use super::place::SocketState;
        match super::place::socket_state(&sock) {
            SocketState::Live => {}
            // A jar that may run from an entry this can't name.
            SocketState::Unknown => return None,
            SocketState::Stale | SocketState::Missing => continue,
        }
        let fields = super::place::describe(&sock).ok()?;
        if let Some((_, b)) = fields.into_iter().find(|(k, _)| k == "build") {
            builds.insert(b);
        }
    }
    Some(builds)
}

/// A look for the binary jars start from, and what it found.
pub(super) struct Look {
    /// Whether the worker was started, held while it is.
    started: Mutex<bool>,
    /// When it was, the last time.
    since: Mutex<Option<Instant>>,
    /// What it found, once it has.
    ready: Mutex<Option<Binary>>,
    landed: Condvar,
    /// spyc is quitting: the worker waits for no binary ([`give_up`]).
    given_up: AtomicBool,
}

/// This session's.
static SESSION: Look = Look::new();

/// The worker of a look, which lands one outcome however it ends: tabs wait on
/// it with no other end but their own close. `None` once it has landed: the look
/// may be the next worker's by then.
pub(super) struct Lands(pub(super) Option<&'static Look>);

impl Lands {
    pub(super) fn land(&mut self, found: Binary) {
        if let Some(look) = self.0.take() {
            look.land(Some(found));
        }
    }
}

impl Drop for Lands {
    fn drop(&mut self) {
        let why = "the look for spyc-jar ended before it found one";
        self.land(Binary::None(why.to_string()));
    }
}

impl Look {
    pub(super) const fn new() -> Self {
        Self {
            started: Mutex::new(false),
            since: Mutex::new(None),
            ready: Mutex::new(None),
            landed: Condvar::new(),
            given_up: AtomicBool::new(false),
        }
    }

    pub(super) fn ready(&self) -> Option<Binary> {
        self.ready
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(super) fn land(&self, found: Option<Binary>) {
        *self.ready.lock().unwrap_or_else(PoisonError::into_inner) = found;
        self.landed.notify_all();
    }

    fn set_since(&self, since: Option<Instant>) {
        *self.since.lock().unwrap_or_else(PoisonError::into_inner) = since;
    }

    fn given_up(&self) -> bool {
        self.given_up.load(Ordering::Relaxed)
    }

    pub(super) fn binary_while(&self, mut wait_on: impl FnMut() -> bool) -> Option<Binary> {
        let mut ready = self.ready.lock().unwrap_or_else(PoisonError::into_inner);
        while ready.is_none() {
            // Asked with the lock let go: what it does may take a while.
            drop(ready);
            if !wait_on() {
                return None;
            }
            ready = self
                .landed
                .wait_timeout_while(
                    self.ready.lock().unwrap_or_else(PoisonError::into_inner),
                    BINARY_POLL,
                    |ready| ready.is_none(),
                )
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        ready.clone()
    }
}

/// Start the store's worker: copy, check, then sweep. Once a session, but the
/// next to ask starts it again when it found no usable `spyc-jar`, which may
/// have been mended, or when the one it found is gone. With no thread to be had
/// it is an error, what the last worker found stands and the next to ask starts
/// it. Whether this ask started it.
pub fn start(root: PathBuf, source: PathBuf, sockets: PathBuf) -> anyhow::Result<bool> {
    start_unless(&SESSION, root, source, sockets)
}

/// [`start`], unless `look` was started and its outcome is awaited or of use.
pub(super) fn start_unless(
    look: &'static Look,
    root: PathBuf,
    source: PathBuf,
    sockets: PathBuf,
) -> anyhow::Result<bool> {
    let mut started = look.started.lock().unwrap_or_else(PoisonError::into_inner);
    let last = look.ready();
    if *started && (look.given_up() || !last.as_ref().is_some_and(Binary::worth_another_look)) {
        return Ok(false);
    }
    // Before the worker starts: it may be done before `spawn` returns.
    look.set_since(Some(Instant::now()));
    look.land(None);
    let spawned = crate::threads::refusable(std::thread::Builder::new())
        .spawn(move || {
            let mut lands = Lands(Some(look));
            let wanted = || !look.given_up();
            let binary = install_while(&root, &source, OURS, &wanted);
            let ours = match &binary {
                Binary::Entry(e) => e.clone(),
                _ => PathBuf::new(),
            };
            if let Some(dir) = ours.parent().filter(|d| !d.as_os_str().is_empty()) {
                *HOLDING.lock().unwrap_or_else(PoisonError::into_inner) = hold(dir);
            }
            lands.land(binary.clone());
            match &binary {
                Binary::Entry(_) => {}
                Binary::Beside(at, why) => crate::stderr_capture::say(format_args!(
                    "spyc: jars start from {} this session; the store's copy can't run ({why})",
                    at.display()
                )),
                Binary::None(_) | Binary::Short(_) if !wanted() => {}
                Binary::None(why) | Binary::Short(why) => {
                    crate::stderr_capture::say(format_args!("spyc: no usable spyc-jar: {why}"));
                }
            }
            let removed = sweep(&root, &sockets, &ours, UNTOUCHED);
            crate::spyc_debug!("jar store sweep: {} entries removed", removed.len());
        })
        .context("no thread could be started to ready spyc-jar");
    match spawned {
        Ok(_) => *started = true,
        Err(e) => {
            // Another tab may wait on it: what was found last stands.
            look.set_since(None);
            look.land(last);
            return Err(e);
        }
    }
    drop(started);
    Ok(true)
}

/// What jars start from this session, for a start that asks now, `start` as
/// [`start`] is; `None` once `wait_on` says no more, as [`Look::binary_while`].
/// A look that was at work before this ask may have read a `spyc-jar` mended
/// since: where it found none of use, one that begins after the ask says.
pub fn ask(
    start: impl Fn() -> anyhow::Result<bool>,
    wait_on: impl FnMut() -> bool,
) -> anyhow::Result<Option<Binary>> {
    ask_of(&SESSION, start, wait_on)
}

/// [`ask`], of `look`.
pub(super) fn ask_of(
    look: &Look,
    start: impl Fn() -> anyhow::Result<bool>,
    mut wait_on: impl FnMut() -> bool,
) -> anyhow::Result<Option<Binary>> {
    let began = start()?;
    let found = look.binary_while(&mut wait_on);
    if began || !found.as_ref().is_some_and(Binary::worth_another_look) {
        return Ok(found);
    }
    // Whoever begins this one, it is after this ask.
    start()?;
    Ok(look.binary_while(&mut wait_on))
}

/// What jars start from this session, once the worker [`start`]ed has it;
/// `None` before, without waiting.
pub fn ready() -> Option<Binary> {
    SESSION.ready()
}

/// Since when the worker [`start`]ed is at work; `None` once it is done, or
/// before it starts.
pub fn waited_on_since() -> Option<Instant> {
    let since = *SESSION.since.lock().unwrap_or_else(PoisonError::into_inner);
    since.filter(|_| ready().is_none())
}

/// Wait for no binary any more, as spyc goes, by a quit or a handover: a `spyc-jar` still slow to
/// say its build is ended, no jar is usable, and every start that waits on
/// the store lands. Changes nothing once the worker is done.
pub fn give_up() {
    SESSION.given_up.store(true, Ordering::Relaxed);
}

/// Whether spyc goes, and so waits for no binary ([`give_up`]).
pub fn given_up() -> bool {
    SESSION.given_up()
}
