//! Where this user's jars live: their sockets in a private directory under the
//! runtime directory, their tokens under spyc's state, and the `spyc-jar`
//! binary beside spyc.
//!
//! The socket directory is `$XDG_RUNTIME_DIR/spyc/jars`, else
//! `$TMPDIR/spyc/jars`, else `/tmp/spyc-<uid>/jars`, and each directory spyc
//! makes there must be this user's, `0700` and not a link before a socket in
//! it is trusted: another user who made `/tmp/spyc-<uid>` first could otherwise
//! put a socket where spyc expects a jar. A pane's jar is found by the path
//! spyc started it at, never worked out again from a changed environment.
//!
//! Every client reaches a jar's socket through this one check (#1404):
//! [`trusted_dir`] before a directory of sockets is read, [`trusted`] before a
//! socket is reached, and the wrappers [`connect`], [`connect_owner`],
//! [`connect_owner_asking`], [`connect_owner_at_most`], [`connect_while`],
//! [`connect_asking`], [`connect_at_most`], [`describe`], [`describe_within`]
//! and [`attach`], the only places spyc connects to a jar. Spawn, adopt,
//! retake, a session's start, `spyc attach`, `spyc shutdown`, `spyc --jars`,
//! the orphan finder, the store's sweep and the MCP proxy that follows
//! `SPYC_JAR_SOCKET` all pass through them, and so does the SSH-agent links'
//! directory beside them (`pane::ssh_agent::prepare`).

use std::io;
use std::path::{Path, PathBuf};

use anyhow::Context;

/// Where one spyc's jars are started and found.
#[derive(Debug, Clone)]
pub struct Place {
    /// The `spyc-jar` to start.
    pub binary: PathBuf,
    /// The directories spyc makes for the sockets, outermost first: each is
    /// checked, and the last holds the sockets.
    pub dirs: Vec<PathBuf>,
    /// Where each jar's token is kept, `0600`, by its socket's name.
    pub tokens: PathBuf,
    /// How long a jar started here holds its program for this spyc to
    /// connect: it ends, having started nothing, when no owner comes in that
    /// time. spyc waits for it to answer while its process runs, so spyc never
    /// gives up on a jar that may still start the program.
    pub hold: std::time::Duration,
    /// How long a repaint after a gap holds the program's size a row off
    /// ([`super::repaint`]).
    pub repaint_hold: std::time::Duration,
}

/// The socket of the jar named `name` in `dir` (`Place::socket`).
pub(super) fn socket_in(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{}.sock", short_name(name)))
}

/// What is said of a jar's socket no jar can bind, its path longer than a
/// socket's can be: `sun_path` holds at most 103 bytes of one on macOS and
/// 107 on Linux. `None` for one that fits (#1851).
pub(super) fn too_long(socket: &Path) -> Option<String> {
    std::os::unix::net::SocketAddr::from_pathname(socket)
        .is_err()
        .then(|| {
            format!(
                "its jar's socket, {}, would be {} bytes, longer than a socket's path can be",
                socket.display(),
                socket.as_os_str().len()
            )
        })
}

/// The first 16 hex digits of `name`'s SHA-256: the name of the socket of
/// the jar named `name`, without its `.sock`.
pub fn short_name(name: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(name.as_bytes())
        .iter()
        .take(8)
        .fold(String::new(), |mut s, b| {
            use std::fmt::Write as _;
            let _ = write!(s, "{b:02x}");
            s
        })
}

/// The socket of this user's jar named `name`, as [`Place::for_this_user`]
/// names it, without readying the place.
pub fn this_users_socket(name: &str) -> PathBuf {
    socket_in(&this_users_sockets(), name)
}

/// The directory this user's jars' sockets are in, as
/// [`Place::for_this_user`] names it, without readying the place.
pub fn this_users_sockets() -> PathBuf {
    let dirs = this_users_dirs();
    dirs.last().cloned().unwrap_or_else(|| PathBuf::from("/"))
}

/// [`socket_dirs`] for this user.
pub(super) fn this_users_dirs() -> Vec<PathBuf> {
    socket_dirs(
        std::env::var_os("XDG_RUNTIME_DIR"),
        std::env::var_os("TMPDIR"),
        rustix::process::getuid().as_raw(),
    )
}

/// What to do about a directory for jars' sockets that can't be used.
pub(super) const INSTEAD: &str = "Mend that, or set $XDG_RUNTIME_DIR to a directory of yours, or \
                                  $TMPDIR where that isn't set, and start spyc again";

impl Place {
    /// This user's: the jar beside the running spyc, sockets in the runtime
    /// directory, tokens in spyc's state directory.
    pub fn for_this_user() -> anyhow::Result<Self> {
        Self::for_this_user_while(|| true)
    }

    /// [`Self::for_this_user`], waiting for the store's check of the jar
    /// while `wait_on` says so; an error once it doesn't.
    pub fn for_this_user_while(wait_on: impl FnMut() -> bool) -> anyhow::Result<Self> {
        let dirs = this_users_dirs();
        start_store()?;
        let ready = super::store::binary_while(wait_on)
            .context("stopped waiting for spyc-jar to start; nothing was started")?;
        let binary = match ready {
            super::store::Binary::Entry(e) | super::store::Binary::Beside(e, _) => e,
            super::store::Binary::None(why) => return Err(super::NoUsableJar(why).into()),
            super::store::Binary::Short(why) => return Err(super::not_started::short(&why)),
        };
        let tokens = tokens_dir()?;
        Ok(Self {
            binary,
            dirs,
            tokens,
            hold: HOLD,
            repaint_hold: super::repaint::REPAINT_HOLD,
        })
    }

    /// Where spyc saves its sessions (`state::sessions::sessions_dir`):
    /// beside the tokens, in spyc's state directory, whichever thread asks.
    fn saved_sessions(&self) -> PathBuf {
        self.tokens.with_file_name("sessions")
    }

    /// The directory the sockets are in.
    pub fn sockets(&self) -> &Path {
        self.dirs.last().map_or(Path::new("/"), PathBuf::as_path)
    }

    /// The socket of the jar named `name`: the first 16 hex digits of the
    /// name's SHA-256, inside macOS's 104-byte limit on a socket's path. Not
    /// the name's own: a tab's id is a v7 UUID, whose leading digits are its
    /// millisecond and a counter, the same for tabs made together.
    pub fn socket(&self, name: &str) -> PathBuf {
        socket_in(self.sockets(), name)
    }

    /// [`Self::socket`], when a jar can bind it; otherwise why not, naming
    /// the directory and what sets it. Asked before a start saves a token or
    /// runs a jar, which would fail on it saying nothing of its length (#1851).
    pub(super) fn bindable_socket(&self, name: &str) -> anyhow::Result<PathBuf> {
        let socket = self.socket(name);
        if let Some(long) = too_long(&socket) {
            anyhow::bail!(
                "the directory for jars' sockets, {}, is too long: {long}. Set $XDG_RUNTIME_DIR \
                 to a shorter one, or $TMPDIR where that isn't set, and start spyc again",
                self.sockets().display()
            );
        }
        Ok(socket)
    }

    /// Make the sessions' directory (`super::session`) this user's alone, and
    /// say where it is.
    pub fn prepare_sessions(&self) -> anyhow::Result<PathBuf> {
        let base = self.dirs.first().cloned().unwrap_or_default();
        let sessions = sessions_dir(&self.dirs);
        for dir in [&base, &sessions] {
            use std::os::unix::fs::DirBuilderExt;
            match std::fs::DirBuilder::new().mode(0o700).create(dir) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e).with_context(|| format!("create {}", dir.display())),
            }
            private_dir(dir)?;
        }
        Ok(sessions)
    }

    /// Make the socket directories this user's alone, or say why they can't
    /// be made or trusted, and what to do.
    pub fn prepare(&self) -> anyhow::Result<()> {
        use std::os::unix::fs::DirBuilderExt;
        for dir in &self.dirs {
            match std::fs::DirBuilder::new().mode(0o700).create(dir) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => anyhow::bail!("{} can't be made: {e}. {INSTEAD}", dir.display()),
            }
            private_dir(dir).map_err(|e| anyhow::anyhow!("{e:#}. {INSTEAD}"))?;
        }
        Ok(())
    }

    /// Refused where the socket directories are there and aren't this user's
    /// alone, or can't be written, so no jar could start: asked before a restart
    /// ends the program it replaces. Whatever else is wrong the start itself says.
    pub fn takes_a_socket(&self) -> anyhow::Result<()> {
        use rustix::fs::{Access, access};
        use rustix::io::Errno;
        for dir in self.dirs.iter().filter(|d| d.symlink_metadata().is_ok()) {
            private_dir(dir).map_err(|e| anyhow::anyhow!("{e:#}. {INSTEAD}"))?;
        }
        let dir = self.sockets();
        match access(dir, Access::WRITE_OK | Access::EXEC_OK) {
            Err(e @ (Errno::ACCESS | Errno::PERM | Errno::ROFS)) => anyhow::bail!(
                "no jar can start in {}: {}. {INSTEAD}",
                dir.display(),
                std::io::Error::from(e)
            ),
            _ => Ok(()),
        }
    }
}

/// Where this user's jars' tokens are kept, by their sockets' names.
pub fn tokens_dir() -> anyhow::Result<PathBuf> {
    Ok(crate::state::state_root()
        .context("no state directory for jar tokens")?
        .join("jar-tokens"))
}

/// The tokens directory of `place`, else [`tokens_dir`]; `None` with no state
/// directory.
pub fn tokens_of(place: Option<&Place>) -> Option<PathBuf> {
    match place {
        Some(place) => Some(place.tokens.clone()),
        None => tokens_dir().ok(),
    }
}

/// The directory sessions' own jars are in, for this user.
pub fn this_users_sessions() -> PathBuf {
    sessions_dir(&socket_dirs(
        std::env::var_os("XDG_RUNTIME_DIR"),
        std::env::var_os("TMPDIR"),
        rustix::process::getuid().as_raw(),
    ))
}

/// How long a pane's jar holds its program for this spyc: far longer than
/// a connect takes, even to a jar whose first run is scanned under load, and
/// a jar whose spyc died meanwhile ends having started nothing.
pub const HOLD: std::time::Duration = std::time::Duration::from_secs(30);

/// Start this user's jar binary store (`super::store`), once a session:
/// at spyc's start when jars are on, so the first jar needn't wait.
pub fn start_store() -> anyhow::Result<()> {
    let source = std::env::current_exe()
        .context("where spyc runs from")?
        .with_file_name("spyc-jar");
    let root = crate::state::state_root()
        .context("no state directory for the jar store")?
        .join("jar-bin");
    let dirs = socket_dirs(
        std::env::var_os("XDG_RUNTIME_DIR"),
        std::env::var_os("TMPDIR"),
        rustix::process::getuid().as_raw(),
    );
    let sockets = dirs.last().cloned().unwrap_or_default();
    super::store::start(root, source, sockets)
}

/// The socket directories for these values of `XDG_RUNTIME_DIR` and
/// `TMPDIR`, outermost first.
pub fn socket_dirs(
    runtime: Option<std::ffi::OsString>,
    tmpdir: Option<std::ffi::OsString>,
    uid: u32,
) -> Vec<PathBuf> {
    let nonempty = |v: Option<std::ffi::OsString>| v.filter(|v| !v.is_empty());
    let base = nonempty(runtime).or_else(|| nonempty(tmpdir)).map_or_else(
        || PathBuf::from(format!("/tmp/spyc-{uid}")),
        |root| PathBuf::from(root).join("spyc"),
    );
    let jars = base.join("jars");
    vec![base, jars]
}

/// The directory sessions' own jars are in (`super::session`), beside the
/// pane jars': `dirs` as [`socket_dirs`] gives them.
pub(super) fn sessions_dir(dirs: &[PathBuf]) -> PathBuf {
    dirs.first()
        .map_or_else(|| PathBuf::from("/"), |base| base.join("sessions"))
}

/// `dir` is a directory, not a link, owned by this user and closed to
/// everyone else: the one check, which spyc's state directory goes through
/// too.
pub use crate::state::private::private_dir;

/// The one check before a client trusts what a directory of jar sockets
/// holds (#1404): `dir` and the directory it is in, the runtime directory's
/// `spyc`, are this user's alone and not links. The one above matters too:
/// whoever can write there can put another `dir` in its place.
pub fn trusted_dir(dir: &Path) -> anyhow::Result<()> {
    let base = dir
        .parent()
        .with_context(|| format!("{} is no directory of jars", dir.display()))?;
    private_dir(base)?;
    private_dir(dir)
}

/// [`trusted_dir`] for the directory `socket` is in, and `socket` itself a
/// socket of this user's, not a link.
pub fn trusted(socket: &Path) -> anyhow::Result<()> {
    trusted_dir(
        socket
            .parent()
            .with_context(|| format!("{} is in no directory", socket.display()))?,
    )?;
    let meta = socket
        .symlink_metadata()
        .with_context(|| format!("look at {}", socket.display()))?;
    own_socket(&meta, socket)
}

/// `meta`, the file at `path`, is a socket of this user's, not a link.
fn own_socket(meta: &std::fs::Metadata, path: &Path) -> anyhow::Result<()> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    anyhow::ensure!(
        meta.file_type().is_socket(),
        "{} isn't a socket (a link?); no jar is trusted there",
        path.display()
    );
    let uid = rustix::process::getuid().as_raw();
    anyhow::ensure!(
        meta.uid() == uid,
        "{} belongs to uid {}, not this user's {uid}; no jar is trusted there",
        path.display(),
        meta.uid()
    );
    Ok(())
}

/// The jars' sockets in `dir`, sorted, once [`trusted_dir`] passes: each
/// `*.sock` that is a socket of this user's. None when `dir` doesn't exist.
pub fn sockets_in(dir: &Path) -> anyhow::Result<Vec<PathBuf>> {
    if dir
        .symlink_metadata()
        .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
    {
        return Ok(Vec::new());
    }
    trusted_dir(dir)?;
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .with_context(|| format!("read {}", dir.display()))?
        .filter_map(Result::ok)
        .filter(|e| {
            e.path().extension().is_some_and(|x| x == "sock")
                && e.metadata()
                    .is_ok_and(|m| own_socket(&m, &e.path()).is_ok())
        })
        .map(|e| e.path())
        .collect();
    found.sort();
    Ok(found)
}

/// [`trusted`] for a client that may ask before its jar binds: the directory
/// always, the socket once its file is there. A socket not made yet is left
/// to `Client::connect`, which waits for it.
pub fn trusted_now(socket: &Path) -> anyhow::Result<()> {
    if socket.symlink_metadata().is_ok() {
        return trusted(socket);
    }
    trusted_dir(
        socket
            .parent()
            .with_context(|| format!("{} is in no directory", socket.display()))?,
    )
}

/// What a connection to `socket` finds at once, tried only once [`trusted`].
#[derive(Debug)]
pub enum Reach {
    /// Something accepted it.
    Answers,
    /// `ECONNREFUSED`: nothing listens there (or, on macOS, its backlog is
    /// full).
    Refused,
    /// Anything else, an untrusted socket included, and why: nothing can be
    /// told.
    Unknown(String),
}

/// [`Reach`] at `socket` now: a socket that isn't [`trusted`] is never
/// connected to.
pub fn reach(socket: &Path) -> Reach {
    if let Err(e) = trusted(socket) {
        return Reach::Unknown(format!("{e:#}"));
    }
    match spyc_jar::client::reach_now(socket) {
        Ok(()) => Reach::Answers,
        Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => Reach::Refused,
        Err(e) => Reach::Unknown(e.to_string()),
    }
}

/// Connect to the jar at `socket` as `role`, once [`trusted_now`].
pub fn connect(
    socket: &Path,
    role: spyc_jar::proto::Role,
    wait: std::time::Duration,
    token: &[u8],
) -> anyhow::Result<(spyc_jar::client::Client, spyc_jar::proto::Msg)> {
    trusted_now(socket)?;
    spyc_jar::client::Client::connect(socket, role, wait, token)
}

/// [`connect`] as the owner of the jar at `socket`, once its start's mark no
/// longer says that no owner has asked it
/// ([`start_mark::asking`](super::start_mark::asking)); `tokens`, where the
/// jar's place keeps its tokens and marks.
// SPYC-TRAP(jar-asked-on-disk-first): an owner's hello may start the jar's
// program, so every one goes through here, [`connect_owner_asking`] or
// [`connect_owner_at_most`].
pub fn connect_owner(
    tokens: &Path,
    socket: &Path,
    wait: std::time::Duration,
    token: &[u8],
) -> anyhow::Result<(spyc_jar::client::Client, spyc_jar::proto::Msg)> {
    super::start_mark::asking(tokens, socket)?;
    connect(socket, spyc_jar::proto::Role::Owner, wait, token)
}

/// [`connect_owner`], waited for as [`connect_asking`] waits.
pub fn connect_owner_asking(
    place: &Place,
    socket: &Path,
    token: &[u8],
    waiting: impl FnMut() -> bool,
) -> anyhow::Result<(spyc_jar::client::Client, spyc_jar::proto::Msg)> {
    super::start_mark::asking(&place.tokens, socket)?;
    connect_asking(socket, spyc_jar::proto::Role::Owner, token, waiting)
}

/// A lookup's connection to the jar at `socket`, once [`trusted`], its
/// welcome waited for no longer than `wait` either.
pub fn connect_within(
    socket: &Path,
    role: spyc_jar::proto::Role,
    wait: std::time::Duration,
) -> anyhow::Result<(spyc_jar::client::Client, spyc_jar::proto::Msg)> {
    trusted(socket)?;
    spyc_jar::client::Client::connect_within(socket, role, wait, &[])
}

/// [`connect`], its welcome waited for on that one connection while
/// `waiting` holds (#1473).
pub fn connect_while(
    socket: &Path,
    role: spyc_jar::proto::Role,
    wait: std::time::Duration,
    token: &[u8],
    waiting: impl FnMut() -> bool,
) -> anyhow::Result<(spyc_jar::client::Client, spyc_jar::proto::Msg)> {
    trusted_now(socket)?;
    spyc_jar::client::Client::connect_while(socket, role, wait, token, waiting)
}

/// [`connect`], its connection tried without waiting and again while
/// `waiting` holds, and its welcome waited for while it does (#1742): only
/// `waiting` gives it up.
pub fn connect_asking(
    socket: &Path,
    role: spyc_jar::proto::Role,
    token: &[u8],
    waiting: impl FnMut() -> bool,
) -> anyhow::Result<(spyc_jar::client::Client, spyc_jar::proto::Msg)> {
    trusted_now(socket)?;
    spyc_jar::client::Client::connect_asking(socket, role, token, waiting)
}

/// [`connect`], given up at `wait` whatever the jar does.
pub fn connect_at_most(
    socket: &Path,
    role: spyc_jar::proto::Role,
    wait: std::time::Duration,
    token: &[u8],
) -> anyhow::Result<(spyc_jar::client::Client, spyc_jar::proto::Msg)> {
    trusted_now(socket)?;
    spyc_jar::client::Client::connect_at_most(socket, role, wait, token)
}

/// [`connect_owner`], given up at `wait` as [`connect_at_most`] is.
pub fn connect_owner_at_most(
    tokens: &Path,
    socket: &Path,
    wait: std::time::Duration,
    token: &[u8],
) -> anyhow::Result<(spyc_jar::client::Client, spyc_jar::proto::Msg)> {
    super::start_mark::asking(tokens, socket)?;
    connect_at_most(socket, spyc_jar::proto::Role::Owner, wait, token)
}

/// What the jar at `socket` says of itself, asked as a lookup, once
/// [`trusted`].
pub fn describe(socket: &Path) -> anyhow::Result<Vec<(String, String)>> {
    trusted(socket)?;
    spyc_jar::client::describe(socket)
}

/// [`describe`], its wait bounded by `wait`.
pub fn describe_within(
    socket: &Path,
    wait: std::time::Duration,
) -> anyhow::Result<Vec<(String, String)>> {
    trusted(socket)?;
    spyc_jar::client::describe_within(socket, wait)
}

/// Attach this terminal to the session's jar at `socket` with `token`, once
/// [`trusted`] (`spyc attach`).
pub fn attach(socket: &Path, token: &[u8]) -> anyhow::Result<()> {
    trusted(socket)?;
    spyc_jar::attach::run(socket, token)
}

/// Whether a jar runs at a socket's path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SocketState {
    /// A jar holds the socket's lock, however busy, or one from before the
    /// lock answers there.
    Live,
    /// The lock is free: its jar is gone.
    Stale,
    /// Nothing can be told: no lock file, and nothing answered at once.
    /// Never removed.
    Unknown,
    Missing,
}

/// SPYC-TRAP(jar-gone-on-evidence): a socket counts as gone only when its
/// jar's lock is free (`JAR_PROTOCOL.md` R32b). A refused connection proves
/// nothing (macOS refuses a full backlog), and deleting a live jar's socket
/// and token can't be undone.
pub fn socket_state(socket: &Path) -> SocketState {
    use spyc_jar::lock::LockState;
    let lock = spyc_jar::lock::state(socket);
    // The lock first: a cleaner can remove a live jar's socket, which the jar
    // binds again a moment later, its lock held throughout.
    if socket.symlink_metadata().is_err() {
        return if lock == LockState::Held {
            SocketState::Live
        } else {
            SocketState::Missing
        };
    }
    match lock {
        LockState::Held => SocketState::Live,
        LockState::Free => SocketState::Stale,
        LockState::Unknown if spyc_jar::client::answers_now(socket) => SocketState::Live,
        LockState::Unknown => SocketState::Unknown,
    }
}

/// Whether the jar at `socket` has gone, on [`socket_state`]'s evidence for
/// `Stale` or `Missing`, read from its files alone: no jar is connected to,
/// so spyc's loop may ask it of each jar a session names.
pub fn gone(socket: &Path) -> bool {
    use spyc_jar::lock::LockState;
    match spyc_jar::lock::state(socket) {
        LockState::Held => false,
        LockState::Free => true,
        LockState::Unknown => socket.symlink_metadata().is_err(),
    }
}

/// How long each look waits for a jar whose connection ended to describe
/// itself, as only a live one can.
const ENDING_LOOK: std::time::Duration = std::time::Duration::from_millis(200);

/// [`socket_state`] once a connection to the jar at `socket` has ended. A
/// held lock is read again until it is free, or the jar describes itself;
/// one still held past [`super::ENDED_LOCK_WAIT`] stays `Live`, as its lock
/// says.
// SPYC-TRAP(jar-lock-outlives-its-connections): an ending process's
// descriptors close in the kernel's order, macOS's from the highest down, so
// a jar's connections close before its lock; one look at the lock as the
// connection ends can find a dead jar's lock held and leave its tab
// `[detached]`.
pub fn state_after_end(socket: &Path) -> SocketState {
    let until = std::time::Instant::now() + super::ENDED_LOCK_WAIT;
    judge_end(
        || socket_state(socket),
        || spyc_jar::lock::state(socket),
        // A jar that sends a kind spyc doesn't know answered, as only a live
        // one can, and the client rule doesn't ask it again.
        || {
            describe_within(socket, ENDING_LOOK)
                .map_or_else(|e| spyc_jar::client::met_in(&e).is_some(), |_| true)
                || std::time::Instant::now() >= until
        },
        || std::thread::sleep(super::ENDING_POLL),
    )
}

/// [`state_after_end`]'s judgement over its looks: `state` at the socket,
/// `lock` read again, `settled` (the jar described itself, or the wait ran
/// out) and `pause` between rounds. A lock freed between the two reads is
/// looked at again, never answered with the `Live` read before it.
pub(super) fn judge_end(
    mut state: impl FnMut() -> SocketState,
    mut lock: impl FnMut() -> spyc_jar::lock::LockState,
    mut settled: impl FnMut() -> bool,
    mut pause: impl FnMut(),
) -> SocketState {
    use spyc_jar::lock::LockState;
    loop {
        let seen = state();
        if seen != SocketState::Live {
            return seen;
        }
        match lock() {
            // Freed since `state` read it held: the next look says so.
            LockState::Free => {}
            // No lock to read: `state` found the jar answering.
            LockState::Unknown => return seen,
            LockState::Held if settled() => return seen,
            LockState::Held => pause(),
        }
    }
}

/// How old a socket must be before a sweep may judge it: a jar binds its
/// socket a moment before it listens, and is refused meanwhile.
pub(super) const SWEEP_AFTER: std::time::Duration = std::time::Duration::from_secs(10);

/// Remove the sockets in `place` at least `age` old whose jars are gone, and
/// their tokens and lock files: the pane jars' and the sessions' (#1402), and
/// the names gone sessions went by. A gone jar whose socket a saved session
/// names is left for that session's restore, and every gone jar while a saved
/// session can't be read or is in a newer format (#1934). Returns how many.
pub(super) fn sweep(place: &Place, age: std::time::Duration) -> usize {
    debug_assert!(
        !crate::handover_fault::in_step(),
        "the jar sweep runs inside a step of a handover"
    );
    let named = std::cell::OnceCell::new();
    let saved = |p: &Path| {
        named
            .get_or_init(|| saved_sockets(place))
            .as_ref()
            .is_none_or(|set| names(set, p))
    };
    let sessions = sessions_dir(&place.dirs);
    let swept =
        sweep_dir(place, place.sockets(), age, &saved) + sweep_dir(place, &sessions, age, &saved);
    super::session::sweep_terminals(&sessions);
    swept + sweep_session_tokens(place) + super::session::sweep_names(&sessions)
}

/// The jars' sockets the sessions saved in `place`'s state name, each tab's,
/// each closed project's tab's and each task's, as saved and as
/// [`resolved`]: what a restore of one of them takes back. `None` when a
/// session may name one the read can't see
/// (`state::sessions::jar_sockets_named_in`).
fn saved_sockets(place: &Place) -> Option<std::collections::BTreeSet<PathBuf>> {
    let named = crate::state::sessions::jar_sockets_named_in(&place.saved_sessions())?;
    let mut dirs = std::collections::BTreeMap::new();
    let spelled: Vec<PathBuf> = named.iter().map(|s| resolved(s, &mut dirs)).collect();
    Some(named.into_iter().chain(spelled).collect())
}

/// Whether `set`, the sockets the saved sessions name ([`saved_sockets`]),
/// names the socket at `socket`: as it is, as [`resolved`], or by the text
/// either reads as, U+FFFD for each byte that isn't UTF-8, which is all a
/// session saved before #1821 holds of a socket whose path isn't UTF-8.
fn names(set: &std::collections::BTreeSet<PathBuf>, socket: &Path) -> bool {
    let real = resolved(socket, &mut std::collections::BTreeMap::new());
    [socket, real.as_path()]
        .into_iter()
        .any(|s| set.contains(s) || set.contains(Path::new(&*s.to_string_lossy())))
}

/// `socket` with its directory's links resolved, so that two spellings of
/// one socket's directory, a `TMPDIR` through a link and the directory it
/// links to, name one socket; as given when its directory can't be resolved.
/// `dirs` holds the directories resolved so far.
fn resolved(
    socket: &Path,
    dirs: &mut std::collections::BTreeMap<PathBuf, Option<PathBuf>>,
) -> PathBuf {
    let (Some(dir), Some(name)) = (socket.parent(), socket.file_name()) else {
        return socket.to_path_buf();
    };
    dirs.entry(dir.to_path_buf())
        .or_insert_with(|| dir.canonicalize().ok())
        .as_ref()
        .map_or_else(|| socket.to_path_buf(), |dir| dir.join(name))
}

/// Forget each session's token whose session is gone on evidence, though
/// nothing may be left of its jar (`session::gone_on_evidence`): a crash
/// with nobody attached, or a logout or reboot that emptied the runtime
/// directory. A pane jar's token, named by its socket's 16 hex digits, is
/// the sockets' sweep's. How many.
fn sweep_session_tokens(place: &Place) -> usize {
    let Ok(entries) = crate::state::private::list(&place.tokens) else {
        return 0;
    };
    let sessions = sessions_dir(&place.dirs);
    let pane_jars = |name: &str| name.len() == 16 && name.bytes().all(|b| b.is_ascii_hexdigit());
    entries
        .into_iter()
        .filter_map(|e| e.name.to_str().map(String::from))
        .filter(|name| !name.starts_with('.') && !pane_jars(name))
        .map(|name| sessions.join(format!("{name}.sock")))
        .filter(|socket| super::session::gone_on_evidence(socket))
        .filter(|socket| super::tokens::forget(place, socket))
        .count()
}

/// [`sweep`], in `dir`, leaving the sockets `saved` says a saved session
/// names.
fn sweep_dir(
    place: &Place,
    dir: &Path,
    age: std::time::Duration,
    saved: &dyn Fn(&Path) -> bool,
) -> usize {
    // Nothing is removed from a directory this user can't trust.
    let Ok(sockets) = sockets_in(dir) else {
        return 0;
    };
    let old_enough = |p: &Path| {
        p.symlink_metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().is_ok_and(|old| old >= age))
    };
    sockets
        .into_iter()
        .filter(|p| old_enough(p))
        // SPYC-TRAP(jar-sweep-keeps-the-fact): a gone jar a saved session
        // names, or may name, keeps its socket and free lock file, from which
        // that session's take-back reads that its jar ended, whichever spyc
        // swept. So does one whose start's mark names a program that runs yet:
        // no save may say so, and the next sweep takes it.
        .filter(|p| {
            socket_state(p) == SocketState::Stale
                && !saved(p)
                && !super::start_mark::names_what_runs(place, p)
                && std::fs::remove_file(p).is_ok()
        })
        .inspect(|p| {
            // A token another machine's spyc keeps under this name is its own,
            // and so is the name (#1848).
            if super::tokens::forget(place, p) {
                let _ = super::session::forget_name(p);
            }
            let _ = std::fs::remove_file(spyc_jar::lock::path(p));
            forget_record(p);
        })
        .count()
        + sweep_lone_records(dir, &old_enough)
}

/// The mark a jar's record carries once spyc has shown it to the user
/// (#1427): its path with `.shown` added, holding the SHA-256 of the record
/// as it was shown. A record without it, or one that has changed since (the
/// tab's next jar at the same socket added to it), is kept.
fn shown_mark(record: &Path) -> PathBuf {
    let mut p = record.as_os_str().to_owned();
    p.push(".shown");
    p.into()
}

/// `text`'s SHA-256, in hex: what a mark holds.
fn digest(text: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(text).iter().fold(String::new(), |mut s, b| {
        use std::fmt::Write as _;
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// Mark the record of the jar at `socket` as shown to the user as it is
/// now, by a tab's note or a line of `spyc --jars`, so a sweep once its jar
/// has gone may take it. Nothing without a record.
pub fn record_shown(socket: &Path) {
    record_shown_at(&spyc_jar::record::path(socket));
}

/// [`record_shown`], for the record at `record`.
pub(super) fn record_shown_at(record: &Path) {
    if let Ok(text) = std::fs::read(record) {
        record_shown_as(record, &text);
    }
}

/// Mark the record at `record` as shown holding `text`, what the user was
/// shown of it.
pub(super) fn record_shown_as(record: &Path, text: &[u8]) {
    let _ = std::fs::write(shown_mark(record), digest(text));
}

/// Whether the record at `record` is all the user was shown of it.
fn shown_whole(record: &Path) -> bool {
    let (Ok(text), Ok(mark)) = (
        std::fs::read(record),
        std::fs::read_to_string(shown_mark(record)),
    ) else {
        return false;
    };
    mark.trim() == digest(&text)
}

/// Take the record at `record` once the user was shown all of it, with its
/// mark; a mark whose record has gone goes too. Whether the record went.
fn forget_shown(record: &Path) -> bool {
    if record.symlink_metadata().is_err() {
        let _ = std::fs::remove_file(shown_mark(record));
        return false;
    }
    if !shown_whole(record) {
        return false;
    }
    let went = std::fs::remove_file(record).is_ok();
    let _ = std::fs::remove_file(shown_mark(record));
    went
}

/// What a sweep takes of the record a gone jar at `socket` left (#1427):
/// the half-written copy a trim stopped part way leaves (`.log.new`)
/// always, and the record itself once all of it has been shown. Whether the
/// record went.
fn forget_record(socket: &Path) -> bool {
    let record = spyc_jar::record::path(socket);
    let mut leftover = record.clone().into_os_string();
    leftover.push(".new");
    let _ = std::fs::remove_file(leftover);
    forget_shown(&record)
}

/// Where the `n`th record set aside at `socket` is: `<socket>.<n>.log`.
fn aside_record(socket: &Path, n: u32) -> PathBuf {
    let mut p = socket.as_os_str().to_owned();
    p.push(format!(".{n}.log"));
    p.into()
}

/// How many records may be set aside at one socket; past it, the oldest go,
/// and the newest says how many.
const ASIDE_AT_MOST: usize = 64;

/// The numbers of the records set aside at `socket`, oldest first: each is
/// numbered one past the newest before it.
fn asides_of(socket: &Path) -> Vec<u32> {
    let (Some(dir), Some(name)) = (socket.parent(), socket.file_name().and_then(|n| n.to_str()))
    else {
        return Vec::new();
    };
    let prefix = format!("{name}.");
    let mut found: Vec<u32> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|e| {
            let file = e.file_name().into_string().ok()?;
            file.strip_prefix(&prefix)?
                .strip_suffix(".log")?
                .parse()
                .ok()
        })
        .collect();
    found.sort_unstable();
    found
}

/// The line the newest record set aside carries when older ones went to keep
/// the bound, its count first.
const WENT: &str = " older record(s) set aside at this socket went, to keep no more than";

/// How many records the one at `record` says went before it.
fn went_before(record: &Path) -> u64 {
    std::fs::read_to_string(record)
        .unwrap_or_default()
        .lines()
        .filter(|l| l.contains(WENT))
        .find_map(|l| l.strip_prefix("spyc: ")?.split(' ').next()?.parse().ok())
        .unwrap_or(0)
}

/// Set aside the record a gone jar left at `socket`, with its mark, before
/// a new jar starts there (#1427): a tab's next jar takes the same socket,
/// and its good end removes only its own record. Where it went, if there was
/// one.
pub(super) fn set_record_aside(socket: &Path) -> Option<PathBuf> {
    let record = spyc_jar::record::path(socket);
    if record.symlink_metadata().is_err() {
        let _ = std::fs::remove_file(shown_mark(&record));
        return None;
    }
    let kept = asides_of(socket);
    let aside = aside_record(socket, kept.last().map_or(1, |n| n + 1));
    // Past the bound the oldest go, never the newest, and it says so.
    let mut went = 0;
    for n in &kept[..kept.len().saturating_sub(ASIDE_AT_MOST - 1)] {
        let old = aside_record(socket, *n);
        went += 1 + went_before(&old);
        let _ = std::fs::remove_file(&old);
        let _ = std::fs::remove_file(shown_mark(&old));
    }
    std::fs::rename(&record, &aside).ok()?;
    let _ = std::fs::remove_file(shown_mark(&aside));
    let _ = std::fs::rename(shown_mark(&record), shown_mark(&aside));
    if went > 0 {
        use std::io::Write as _;
        let _ = std::fs::OpenOptions::new()
            .append(true)
            .open(&aside)
            .and_then(|mut f| writeln!(f, "spyc: {went}{WENT} {ASIDE_AT_MOST}."));
    }
    Some(aside)
}

/// Whether `name`, in a socket directory, is a record set aside: its
/// socket's file name, then `.<n>.log`.
fn is_aside(name: &str) -> bool {
    name.strip_suffix(".log")
        .and_then(|rest| rest.rsplit_once('.'))
        .is_some_and(|(socket, n)| {
            Path::new(socket)
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("sock"))
                && !n.is_empty()
                && n.bytes().all(|b| b.is_ascii_digit())
        })
}

/// The socket a record file in `dir` named `name` belongs to: its record,
/// a trim's leftover, or the mark of its showing.
fn record_owner(dir: &Path, name: &str) -> Option<PathBuf> {
    let socket = [".log.shown", ".log.new", ".log"]
        .iter()
        .find_map(|suffix| name.strip_suffix(suffix))?;
    let socket = dir.join(socket);
    socket
        .extension()
        .is_some_and(|x| x == "sock")
        .then_some(socket)
}

/// What a sweep takes of the records in `dir` whose jar's socket has gone,
/// and of those set aside, once `old_enough` (see [`forget_record`]). How
/// many records went.
fn sweep_lone_records(dir: &Path, old_enough: &dyn Fn(&Path) -> bool) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let old: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| old_enough(p))
        .collect();
    let name = |p: &PathBuf| p.file_name()?.to_str().map(String::from);
    let owners: std::collections::BTreeSet<PathBuf> = old
        .iter()
        .filter_map(|p| record_owner(dir, &name(p)?))
        .filter(|socket| socket.symlink_metadata().is_err())
        .collect();
    let asides: std::collections::BTreeSet<PathBuf> = old
        .iter()
        .filter_map(|p| {
            let n = name(p)?;
            let record = n.strip_suffix(".shown").unwrap_or(&n);
            is_aside(record).then(|| dir.join(record))
        })
        .collect();
    owners.iter().filter(|socket| forget_record(socket)).count()
        + asides.iter().filter(|record| forget_shown(record)).count()
}

/// Every jar's record in `dir` whose socket has gone, as its socket's path.
pub(super) fn lone_records(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().to_str()?.to_string();
            name.strip_suffix(".log")?;
            record_owner(dir, &name)
        })
        .filter(|socket| socket.symlink_metadata().is_err())
        .collect();
    found.sort();
    found
}

/// Every record in `dir` set aside for a jar that failed before its tab's
/// next jar started at the same socket.
pub(super) fn aside_records(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_str().is_some_and(is_aside))
        .map(|e| e.path())
        .collect();
    found.sort();
    found
}

#[cfg(test)]
mod tests;
