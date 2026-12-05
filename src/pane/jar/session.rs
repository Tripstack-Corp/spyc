//! A session's own jar (S4, decision D): the jar spyc itself runs in, so a
//! spyc outlives the terminal it was started from. It is a jar like a pane's,
//! kept apart by where it lives: `<runtime>/spyc/sessions/<SESSION_NAME>.sock`,
//! beside the pane jars' directory, named by the session it started as. That
//! name is its address and never changes; `:name` gives the session another
//! to go by, kept under spyc's state by its address ([`shown_name`]), and
//! `spyc attach` finds the session by either.
//!
//! spyc is in its own jar when `SPYC_JAR_SOCKET` names a socket in that
//! directory and the jar takes spyc as its program, which the jar knows by
//! spyc's pid. Every pane's program sees `SPYC_JAR_SOCKET` too, naming its own
//! jar: a spyc that is a pane's program sees a pane jar's socket and runs as a
//! plain spyc, and the pid check refuses a spyc started from a shell that
//! inherited a session jar's.
//!
//! The jar tells its program when a terminal attaches and when it leaves.
//! [`OwnJar::watch`] hears that on a thread of its own and wakes the loop,
//! which sets the terminal up again on each attach (`app::proc`).

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::Context;
use spyc_jar::client::{Client, Sender};
use spyc_jar::proto::{Msg, Role};
use spyc_jar::state::{OWNER_LEFT, OwnerLeft};

use super::place::this_users_sessions;

/// How long spyc waits on its own jar at start: past the longest a jar is
/// silent, parked for an upgrade (asserted in `super`), so a busy jar isn't
/// taken for none.
pub(super) const LINK_WAIT: Duration = Duration::from_secs(20);

/// spyc's link to its own jar, as its program.
pub struct OwnJar {
    /// The name the session goes by.
    name: String,
    /// Its socket's name, which never changes.
    address: String,
    socket: PathBuf,
    /// Until [`Self::watch`] takes it.
    client: Option<Client>,
    /// The connection's sending half, once [`Self::watch`] has split it.
    tx: Option<Sender>,
    attached: Arc<AtomicBool>,
    attaches: Arc<AtomicU64>,
}

impl OwnJar {
    /// A link to no jar, named `name` at `socket`: what a test's spyc in
    /// its own jar restores by.
    #[cfg(test)]
    pub fn named(name: &str, socket: PathBuf) -> Self {
        Self {
            name: name.to_string(),
            address: name.to_string(),
            socket,
            client: None,
            tx: None,
            attached: Arc::new(AtomicBool::new(false)),
            attaches: Arc::new(AtomicU64::new(0)),
        }
    }

    /// The name the session goes by: its name file's, else its address.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The jar's socket's name: where `spyc attach` reaches it, whatever the
    /// session is called.
    pub fn address(&self) -> &str {
        &self.address
    }

    /// Keep the name an older spyc wrote beside the socket under spyc's
    /// state (#1572), at spyc's start: never in a step of a handover.
    pub fn keep_name_in_state(&self) {
        keep_name_in_state(&self.socket);
    }

    /// Have the session go by `name`, its socket kept.
    pub fn rename(&mut self, name: &str) -> anyhow::Result<()> {
        write_name(&self.socket, name)?;
        self.name = name.to_string();
        Ok(())
    }

    /// Whether the terminal attached now reaches this machine over SSH, as its
    /// client told the jar (`spyc_jar::attach::TERMINAL_KEY`); `None` when it
    /// didn't say (an older client) or the jar can't be asked.
    pub fn terminal_over_ssh(&self) -> Option<bool> {
        let fields = super::place::describe(&self.socket).ok()?;
        let (_, kind) = fields
            .iter()
            .find(|(k, _)| k == spyc_jar::attach::TERMINAL_KEY)?;
        Some(kind == spyc_jar::attach::terminal_kind(true))
    }

    /// Why the terminal attached last left, as the jar recorded it. `None`
    /// when the jar can't be asked or doesn't say: one built before it did,
    /// or one still ending a terminal spyc detached.
    pub fn why_left(&self) -> Option<OwnerLeft> {
        let fields = super::place::describe(&self.socket).ok()?;
        let (_, word) = fields.iter().find(|(k, _)| k == OWNER_LEFT)?;
        OwnerLeft::from_word(word)
    }

    /// The session jar's socket.
    pub fn socket(&self) -> &Path {
        &self.socket
    }

    /// Forget this session's token: spyc ends it for good, and its jar with
    /// it ([`forget_token`]).
    pub fn forget_token(&self) {
        forget_token(&self.socket);
    }

    /// Whether a terminal is attached.
    pub fn attached(&self) -> bool {
        self.attached.load(Ordering::SeqCst)
    }

    /// How many terminals have attached since spyc linked, the one attached
    /// then not counted. Read after [`Self::attached`]: an attach is counted
    /// before it is marked attached, so a terminal seen attached is counted.
    pub fn attaches(&self) -> u64 {
        self.attaches.load(Ordering::SeqCst)
    }

    /// Have the jar end its client, once what spyc wrote before asking (its
    /// terminal's reset) has reached it. spyc stops drawing at once rather
    /// than when the jar says the client left. `false` when the jar can't be
    /// asked.
    pub fn detach_client(&self) -> bool {
        self.attached.store(false, Ordering::SeqCst);
        self.tx
            .as_ref()
            .is_some_and(|tx| tx.send(&Msg::Detach).is_ok())
    }

    /// Hear the jar's attaches and detaches on a thread of its own, calling
    /// `wake` after each.
    pub fn watch(&mut self, wake: impl Fn() + Send + 'static) {
        let Some(client) = self.client.take() else {
            return;
        };
        let (attached, attaches) = (Arc::clone(&self.attached), Arc::clone(&self.attaches));
        // The jar holds no deadline over its program's connection, so the
        // thread only waits.
        let (mut rx, tx) = client.split();
        self.tx = Some(tx.clone());
        let spawned = std::thread::Builder::new()
            .name("own-jar".into())
            .spawn(move || {
                let _keep_open = tx;
                loop {
                    match rx.recv(WATCH_IDLE) {
                        Ok(Some(Msg::Attached)) => {
                            attaches.fetch_add(1, Ordering::SeqCst);
                            attached.store(true, Ordering::SeqCst);
                            wake();
                        }
                        Ok(Some(Msg::Detached)) => {
                            attached.store(false, Ordering::SeqCst);
                            wake();
                        }
                        Ok(_) => {}
                        Err(_) => return,
                    }
                }
            });
        if let Err(e) = spawned {
            crate::spyc_debug!("own jar: no watcher: {e:#}");
        }
    }
}

/// The socket of spyc's own jar: `socket`, its `SPYC_JAR_SOCKET`, when the
/// directory it is in is `sessions`. Both are compared as given, so the
/// caller resolves them alike.
pub fn own_jar_socket(socket: &Path, sessions: &Path) -> Option<PathBuf> {
    let in_sessions = socket.parent() == Some(sessions);
    let named = socket.extension() == Some(OsStr::new("sock"))
        && socket.file_stem().is_some_and(|s| !s.is_empty());
    (in_sessions && named).then(|| socket.to_path_buf())
}

/// The socket of the session jar this spyc runs in, as its
/// `SPYC_JAR_SOCKET` gives it; `None` for a plain spyc.
pub fn own_session() -> Option<PathBuf> {
    let env = std::env::var_os("SPYC_JAR_SOCKET")?;
    // SPYC-TRAP(own-jar-by-place): spyc is in its own jar only when the
    // socket is in the sessions directory; every pane's program has a
    // `SPYC_JAR_SOCKET` too, and a spyc run as one must not take that jar for
    // its own.
    let resolved = |p: &Path| std::fs::canonicalize(p).ok();
    let given = PathBuf::from(env);
    let canonical = resolved(given.parent()?)?.join(given.file_name()?);
    own_jar_socket(&canonical, &resolved(&this_users_sessions())?)?;
    Some(given)
}

/// What the lock of the session jar in `sessions` going by `name` says, by
/// its address or its name file, when there is one whose lock can be read
/// (#1352). This spyc's own, at `own`, is passed over: it holds this
/// spyc, and says nothing of another. Nothing is read in a directory this
/// user can't trust.
pub fn lock_named(
    sessions: &Path,
    name: &str,
    own: Option<&Path>,
) -> Option<spyc_jar::lock::LockState> {
    use spyc_jar::lock::LockState;
    super::place::trusted_dir(sessions).ok()?;
    let own = own.and_then(Path::file_name);
    std::fs::read_dir(sessions)
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|e| {
            let file = e.file_name().into_string().ok()?;
            let address = [".sock.lock", ".sock", ".name"]
                .iter()
                .find_map(|suffix| file.strip_suffix(suffix))?;
            Some(sessions.join(format!("{address}.sock")))
        })
        .filter(|socket| socket.file_name() != own)
        .filter(|socket| shown_name(socket).as_deref() == Some(name))
        .map(|socket| spyc_jar::lock::state(&socket))
        .find(|state| *state != LockState::Unknown)
}

/// Link to spyc's own jar when it runs in one, as its program; `None` for a
/// plain spyc.
pub fn link_own() -> Option<OwnJar> {
    let given = own_session()?;
    // SPYC-TRAP(own-jar-at-given-path): resolved only to compare. The jar is
    // reached where it was bound, at the path it was given: the resolved one
    // can be too long for a socket (`/tmp` is `/private/tmp` on macOS).
    match link(&given) {
        Ok(jar) => Some(jar),
        Err(e) => {
            crate::spyc_debug!("own jar: {} won't take this spyc: {e:#}", given.display());
            None
        }
    }
}

/// Connect to the jar at `socket` as its program, and ask whether a terminal
/// is attached: the jar says `attached` at once to a program that connects
/// while it has an owner, and its description, asked after, follows that.
fn link(socket: &Path) -> anyhow::Result<OwnJar> {
    let (mut client, _) = super::place::connect(socket, Role::Program, LINK_WAIT, b"")?;
    client.send(&Msg::Describe)?;
    let until = Instant::now() + LINK_WAIT;
    let mut attached = false;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        anyhow::ensure!(!left.is_zero(), "the jar didn't describe itself");
        match client.recv(left)? {
            Some(Msg::Attached) => attached = true,
            Some(Msg::Detached) => attached = false,
            Some(Msg::Description { fields }) => {
                attached |= fields.iter().any(|(k, v)| k == "owner" && v == "connected");
                break;
            }
            _ => {}
        }
    }
    let address = socket
        .file_stem()
        .map_or_default(|s| s.to_string_lossy().into_owned());
    Ok(OwnJar {
        name: shown_name(socket).unwrap_or_else(|| address.clone()),
        address,
        socket: socket.to_path_buf(),
        client: Some(client),
        tx: None,
        attached: Arc::new(AtomicBool::new(attached)),
        attaches: Arc::new(AtomicU64::new(0)),
    })
}

/// The socket of session `name`'s own jar in `sessions`, when one can be
/// bound there: `sun_path` holds at most 103 bytes of a path on macOS and 107
/// on Linux, and a session whose socket is longer can't start its jar.
pub fn socket_in(sessions: &Path, name: &str) -> anyhow::Result<PathBuf> {
    let socket = sessions.join(format!("{name}.sock"));
    if std::os::unix::net::SocketAddr::from_pathname(&socket).is_err() {
        anyhow::bail!(
            "{name} is too long a session name here: its jar's socket, {}, would be {} bytes, \
             longer than a socket's path can be",
            socket.display(),
            socket.as_os_str().len()
        );
    }
    Ok(socket)
}

/// Whether the session whose jar is at `socket` is gone, on evidence alone
/// (SPYC-TRAP jar-gone-on-evidence): its jar's lock free, or its jar holding
/// only its spyc's exit, or, with nothing left of the jar to judge (a jar
/// ends by removing its socket and lock; a logout or reboot may empty the
/// runtime directory), the spyc its newest saved session names gone by its
/// start time. A held lock is a running jar however its socket file fares,
/// and a session no file speaks for keeps its token.
pub fn gone_on_evidence(socket: &Path) -> bool {
    use spyc_jar::lock::LockState;
    match spyc_jar::lock::state(socket) {
        LockState::Free => true,
        LockState::Held => super::place::describe(socket)
            .is_ok_and(|fields| fields.iter().any(|(k, _)| k == "exit")),
        LockState::Unknown => {
            if super::place::socket_state(socket) == super::place::SocketState::Live {
                return false;
            }
            let address = socket.file_stem().map(|s| s.to_string_lossy().into_owned());
            let names: Vec<String> = address.into_iter().chain(shown_name(socket)).collect();
            crate::state::sessions::load_manifests()
                .into_iter()
                .filter(|m| names.contains(&m.name))
                .max_by_key(|m| m.epoch_secs)
                .is_some_and(|m| m.pid.is_some() && !m.running())
        }
    }
}

/// Whether `token` opens the session jar at `socket`, as the jar itself
/// answers (the 3.0 review, E1): a control request on spyc's MCP socket must
/// carry it. The jar compares it with the only copy that counts, its own, in
/// time that doesn't depend on where they differ, and refuses an empty or
/// partial one. Asked as a reader that closes at once. An error when the jar
/// doesn't answer.
pub fn admits(socket: &Path, token: &[u8], wait: Duration) -> anyhow::Result<bool> {
    match super::place::connect(socket, Role::Reader, wait, token) {
        Ok(_) => Ok(true),
        Err(e) if e.downcast_ref::<spyc_jar::client::Refusal>().is_some() => Ok(false),
        Err(e) => Err(e),
    }
}

/// The token kept for the session whose jar is at `socket`: what `spyc
/// attach`, `spyc shutdown` and `:attach project` present to it and its
/// spyc.
pub fn token_of(socket: &Path) -> Option<Vec<u8>> {
    super::tokens::load_in(&super::place::tokens_dir().ok()?, socket)
}

/// Forget the token of the session whose jar is at `socket`, once its jar
/// has ended or is ending (the 3.0 review, E7): it opens nothing any more,
/// and a token kept for a name is what a socket planted under that name
/// would collect.
pub fn forget_token(socket: &Path) {
    if let Ok(dir) = super::place::tokens_dir() {
        super::tokens::forget_in(&dir, socket);
    }
}

/// Where each session's name is kept, by its address: under spyc's state,
/// as its jar's token is, and not beside its socket, where the runtime
/// directory's cleanup reaches it (#1572: macOS's `dirhelper` removes a file
/// in `$TMPDIR` nobody has read for three days).
fn names_dir() -> Option<PathBuf> {
    Some(crate::state::state_root()?.join("session-names"))
}

/// The file holding the name the session at `socket` goes by, once `:name`
/// has given it one.
fn name_path(socket: &Path) -> Option<PathBuf> {
    Some(names_dir()?.join(socket.file_stem()?))
}

/// The file beside a session's socket where a spyc before #1572 kept its
/// name, `<ADDRESS>.name`: read when spyc's state holds none.
pub fn name_file(socket: &Path) -> PathBuf {
    socket.with_extension("name")
}

/// The name in `file`, as `:name` would spell it.
fn read_name(file: &Path) -> Option<String> {
    std::fs::read_to_string(file)
        .ok()
        .and_then(|s| crate::state::session_names::normalize(s.trim()))
}

/// The name the session at `socket` goes by: the one kept for it under
/// spyc's state, else the one an older spyc kept beside its socket, else its
/// address. `None` for a path with no file name.
pub fn shown_name(socket: &Path) -> Option<String> {
    let address = socket.file_stem()?.to_str()?.to_string();
    let named = name_path(socket)
        .and_then(|file| read_name(&file))
        .or_else(|| read_name(&name_file(socket)));
    Some(named.unwrap_or(address))
}

/// Record `name` as the one the session at `socket` goes by, renamed into
/// place so no reader sees half of it.
#[track_caller]
pub fn write_name(socket: &Path, name: &str) -> anyhow::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let (Some(dir), Some(file)) = (names_dir(), name_path(socket)) else {
        anyhow::bail!("no state directory for the session's name");
    };
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .with_context(|| format!("create {}", dir.display()))?;
    // Hidden, so the sweep reads no address in it.
    let mut part_name = std::ffi::OsString::from(".");
    part_name.push(file.file_name().unwrap_or_default());
    part_name.push(".part");
    let part = dir.join(part_name);
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&part)
        .and_then(|mut f| f.write_all(format!("{name}\n").as_bytes()))
        .with_context(|| format!("write {}", part.display()))?;
    std::fs::rename(&part, &file).with_context(|| format!("write {}", file.display()))?;
    // An older spyc's name beside the socket is this session's no longer.
    let _ = std::fs::remove_file(name_file(socket));
    crate::handover_fault::wrote(crate::handover_fault::Wrote::Name);
    Ok(())
}

/// Forget the name the session at `socket` went by, wherever it was kept.
pub(super) fn forget_name(socket: &Path) -> anyhow::Result<()> {
    for file in name_path(socket).into_iter().chain([name_file(socket)]) {
        match std::fs::remove_file(&file) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("remove {}", file.display())),
        }
    }
    Ok(())
}

/// Move the name an older spyc kept beside `socket` under spyc's state, so
/// a session renamed before #1572 keeps its name past the runtime
/// directory's cleanup. Nothing to do when spyc's state holds one already.
fn keep_name_in_state(socket: &Path) {
    if name_path(socket).is_none_or(|kept| kept.exists()) {
        return;
    }
    let Some(name) = read_name(&name_file(socket)) else {
        return;
    };
    if let Err(e) = write_name(socket, &name) {
        crate::spyc_debug!("session name {name} stays beside its socket: {e:#}");
    }
}

/// Forget the name of each session gone on evidence ([`gone_on_evidence`]),
/// as its token is forgotten (`place::sweep`). How many.
pub(super) fn sweep_names(sessions: &Path) -> usize {
    let Some(entries) = names_dir().and_then(|dir| std::fs::read_dir(dir).ok()) else {
        return 0;
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().to_str().map(String::from))
        .filter(|address| !address.starts_with('.'))
        .map(|address| sessions.join(format!("{address}.sock")))
        .filter(|socket| gone_on_evidence(socket))
        .filter(|socket| forget_name(socket).is_ok())
        .count()
}

/// The own jar's watcher's wait between frames: it wakes on one, and the jar
/// holds no deadline over its program's connection.
const WATCH_IDLE: Duration = Duration::from_secs(3600);

/// How often a handover looks for the jar it started to be up.
const START_POLL: Duration = Duration::from_millis(20);

/// Start the own jar of the session `name`: at `sessions/<name>.sock`,
/// running `argv` in `cwd` at once, with no terminal until one attaches. Its
/// token is kept where `spyc attach` reads it. In `place`, else this
/// user's, as a tab's jar is.
#[cfg(test)]
pub fn start(
    place: Option<super::place::Place>,
    name: &str,
    argv: Vec<String>,
    cwd: &Path,
    size: (u16, u16),
) -> anyhow::Result<PathBuf> {
    start_noting(place, name, argv, cwd, size, || {})
}

/// [`start`], calling `waiting` once when another start holds the lock every
/// start in the sessions directory takes ([`starting`]), so the user can be
/// told what the start waits for.
pub fn start_noting(
    place: Option<super::place::Place>,
    name: &str,
    argv: Vec<String>,
    cwd: &Path,
    size: (u16, u16),
    waiting: impl FnOnce(),
) -> anyhow::Result<PathBuf> {
    let place = match place {
        Some(place) => place,
        None => super::place::Place::for_this_user()?,
    };
    start_in(&place, name, (argv, cwd), size, waiting)
}

/// [`start`], with the jar and its directories `place` names.
pub(super) fn start_in(
    place: &super::place::Place,
    name: &str,
    (argv, cwd): (Vec<String>, &Path),
    (rows, cols): (u16, u16),
    waiting: impl FnOnce(),
) -> anyhow::Result<PathBuf> {
    use super::place::{SocketState, socket_state};
    let sessions = place.prepare_sessions()?;
    let socket = socket_in(&sessions, name)?;
    // Held until the jar is bound, or its start given up: a second start of
    // the name then finds the first's jar there.
    let _starting = starting(&sessions, place.hold.saturating_mul(2), waiting)?;
    match socket_state(&socket) {
        // Another jar may be bound at the name: it is that session's, and
        // only a bind of this one's own could make it this one's (#1742).
        SocketState::Live | SocketState::Unknown => return Err(NameTaken(name.to_string()).into()),
        SocketState::Stale => {
            std::fs::remove_file(&socket)
                .with_context(|| format!("remove {}", socket.display()))?;
        }
        SocketState::Missing => {}
    }
    // A name the last session at this address went by isn't this one's.
    forget_name(&socket)?;
    // What the token file held: a starter that skipped the start lock may
    // have kept its jar's there, and bound first.
    let prior = super::tokens::load(place, &socket);
    let token = super::tokens::new()?;
    super::tokens::save(place, &socket, &token)?;
    crate::handover_fault::reached(crate::handover_fault::Point::SessionTokenSaved);
    let start = spyc_jar::cli::Start {
        token,
        socket: socket.clone(),
        cwd: Some(cwd.to_path_buf()),
        rows,
        cols,
        hold: None,
        exit_linger: None,
        argv,
    };
    // SPYC-TRAP(jar-token-stdin): the token goes on the jar's standard
    // input, never in its arguments or environment; as a file, never a pipe
    // (`crate::child_io`).
    let input = crate::child_io::input(&start.encode()).context("hand the jar its start")?;
    // Only its start, of spyc's descriptors (#1614).
    let mut jar = spyc_jar::spawn::Spawn::new(&place.binary)
        .arg0(format!("spyc-jar {name}"))
        .args(["--wire", &spyc_jar::proto::VERSION.to_string()])
        .stdin(input)
        .spawn()
        .with_context(|| format!("start {}", place.binary.display()))?;
    // Its point is the caller's (`detach.jar-started`, `move.jar-started`),
    // once this returns with the jar live.
    crate::handover_fault::wrote(crate::handover_fault::Wrote::SessionJar);
    let until = Instant::now() + place.hold;
    let ours = |token: &[u8]| super::tokens::load(place, &socket).as_deref() == Some(token);
    while socket_state(&socket) != SocketState::Live {
        if Instant::now() >= until || jar.try_wait().is_ok_and(|exit| exit.is_some()) {
            let _ = jar.kill();
            let _ = jar.wait();
            // The jar never came up: it, and its token, are for no spyc to
            // read, and the handover stays where it is.
            crate::handover_fault::kept();
            if ours(&start.token) {
                give_back_token(place, &socket, prior.as_deref());
            }
            crate::handover_fault::kept();
            // Another session's jar bound the name first.
            if socket_state(&socket) == SocketState::Live {
                return Err(NameTaken(name.to_string()).into());
            }
            anyhow::bail!("{name}'s jar didn't start");
        }
        std::thread::sleep(START_POLL);
    }
    // SPYC-TRAP(session-bound-by-its-own-jar): a live socket at the name is
    // this start's only once the jar bound there says it is this one; else a
    // starter that skipped the lock bound it first, and its token is its own.
    if !bound_by(&socket, jar.id(), place.hold) {
        let _ = jar.kill();
        let _ = jar.wait();
        crate::handover_fault::kept();
        if ours(&start.token) {
            give_back_token(place, &socket, prior.as_deref());
        }
        crate::handover_fault::kept();
        return Err(NameTaken(name.to_string()).into());
    }
    Ok(socket)
}

/// Put back what the token file of the jar at `socket` held before a start
/// wrote its own there, `prior`: none, or another starter's. A starter that
/// skips the start lock and saves between that read and this write loses its
/// token here; that race is not handled.
fn give_back_token(place: &super::place::Place, socket: &Path, prior: Option<&[u8]>) {
    match prior {
        Some(prior) => {
            let _ = super::tokens::save(place, socket, prior);
        }
        None => super::tokens::forget(place, socket),
    }
}

/// The lock file every session jar's start in a sessions directory takes.
const STARTING: &str = "starting.lock";

/// Take the lock every session jar's start in `sessions` holds from the look
/// at its name to its jar bound there (#1742), waiting up to `wait` for
/// another start to finish, and calling `waiting` once when it does: two
/// starts of one name at once each found it free, and each took the jar that
/// bound first for its own. A `flock`, so two starts in one process exclude
/// each other as two processes do.
fn starting(
    sessions: &Path,
    wait: Duration,
    waiting: impl FnOnce(),
) -> anyhow::Result<std::fs::File> {
    use rustix::fs::{FlockOperation, flock};
    use std::os::unix::fs::OpenOptionsExt;
    let at = sessions.join(STARTING);
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(&at)
        .with_context(|| format!("open {}", at.display()))?;
    let until = Instant::now() + wait;
    let mut waiting = Some(waiting);
    loop {
        match flock(&file, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => return Ok(file),
            Err(rustix::io::Errno::WOULDBLOCK) if Instant::now() < until => {
                if let Some(waiting) = waiting.take() {
                    waiting();
                }
                std::thread::sleep(START_POLL);
            }
            Err(rustix::io::Errno::WOULDBLOCK) => {
                anyhow::bail!("another session's jar is still starting")
            }
            Err(e) => return Err(e).with_context(|| format!("lock {}", at.display())),
        }
    }
}

/// Whether the jar bound at `socket` says it is the process `pid`.
fn bound_by(socket: &Path, pid: u32, wait: Duration) -> bool {
    let pid = pid.to_string();
    super::place::describe_within(socket, wait).is_ok_and(|said| {
        said.iter()
            .any(|(key, value)| key == "pid" && *value == pid)
    })
}

/// A session jar's start refused because another session's jar is bound at
/// its name, or may be: a session goes by a name once its socket is bound
/// there, and another one is bound (#1742).
#[derive(Debug)]
pub struct NameTaken(pub String);

impl std::fmt::Display for NameTaken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} already runs in a jar of its own", self.0)
    }
}

impl std::error::Error for NameTaken {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_socket_in_the_sessions_directory_is_spycs_own_jar() {
        let sessions = Path::new("/run/u/spyc/sessions");
        let own = sessions.join("CORIANDER_CLOVE.sock");
        assert_eq!(own_jar_socket(&own, sessions), Some(own.clone()));
    }

    #[test]
    fn a_session_goes_by_its_name_file_else_its_address() {
        let state = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        crate::state::with_state_root(state.path(), || {
            let socket = dir.path().join("CORIANDER_CLOVE.sock");
            assert_eq!(shown_name(&socket).as_deref(), Some("CORIANDER_CLOVE"));
            write_name(&socket, "GENERAL_WORK").unwrap();
            assert_eq!(shown_name(&socket).as_deref(), Some("GENERAL_WORK"));
            let kept = name_path(&socket).unwrap();
            assert!(kept.exists());
            assert!(
                !kept.with_file_name(".CORIANDER_CLOVE.part").exists(),
                "renamed into place"
            );
            write_name(&socket, "GINGER").unwrap();
            assert_eq!(shown_name(&socket).as_deref(), Some("GINGER"));
            std::fs::write(&kept, " \n").unwrap();
            assert_eq!(
                shown_name(&socket).as_deref(),
                Some("CORIANDER_CLOVE"),
                "an empty name file names nothing"
            );
        });
    }

    /// A session renamed by a spyc before #1572 has its name beside its
    /// socket: it still goes by it, and once spyc links to its own jar the
    /// name is kept under spyc's state, past the runtime directory's
    /// cleanup. A name spyc's state holds already wins over the old file.
    #[test]
    fn a_name_an_older_spyc_kept_beside_the_socket_moves_under_spycs_state() {
        let state = tempfile::tempdir().unwrap();
        let runtime = tempfile::tempdir().unwrap();
        crate::state::with_state_root(state.path(), || {
            let socket = runtime.path().join("CORIANDER_CLOVE.sock");
            std::fs::write(name_file(&socket), "GENERAL_WORK\n").unwrap();
            assert_eq!(shown_name(&socket).as_deref(), Some("GENERAL_WORK"));
            keep_name_in_state(&socket);
            std::fs::remove_file(name_file(&socket)).ok();
            assert_eq!(shown_name(&socket).as_deref(), Some("GENERAL_WORK"));

            std::fs::write(name_file(&socket), "GINGER\n").unwrap();
            keep_name_in_state(&socket);
            assert_eq!(
                shown_name(&socket).as_deref(),
                Some("GENERAL_WORK"),
                "the name kept in spyc's state is the one that counts"
            );
        });
    }

    /// Starting a session's jar forgets the name the last session at its
    /// address went by, kept under spyc's state, before the jar is spawned:
    /// the new session goes by its address. Here the jar's binary fails at
    /// once, which ends the start early.
    #[test]
    fn a_session_started_at_an_address_goes_by_that_address() {
        let state = tempfile::tempdir().unwrap();
        let runtime = tempfile::tempdir().unwrap();
        crate::state::with_state_root(state.path(), || {
            let place = super::super::place::Place {
                binary: PathBuf::from("/usr/bin/false"),
                dirs: vec![
                    runtime.path().join("spyc"),
                    runtime.path().join("spyc").join("jars"),
                ],
                tokens: state.path().join("jar-tokens"),
                hold: Duration::from_secs(5),
                repaint_hold: Duration::from_secs(1),
            };
            let sessions = place.prepare_sessions().unwrap();
            let socket = sessions.join("CORIANDER_CLOVE.sock");
            write_name(&socket, "GENERAL_WORK").unwrap();
            let started = start_in(
                &place,
                "CORIANDER_CLOVE",
                (vec!["/bin/true".into()], runtime.path()),
                (24, 80),
                || {},
            );
            assert!(started.is_err(), "a jar that exits at once starts nothing");
            assert_eq!(shown_name(&socket).as_deref(), Some("CORIANDER_CLOVE"));
        });
    }

    /// A session jar started at an address takes none of the names a
    /// session before it there went by, wherever they were kept.
    #[test]
    fn a_new_session_at_an_address_forgets_the_name_kept_for_it() {
        let state = tempfile::tempdir().unwrap();
        let runtime = tempfile::tempdir().unwrap();
        crate::state::with_state_root(state.path(), || {
            let socket = runtime.path().join("CORIANDER_CLOVE.sock");
            write_name(&socket, "GENERAL_WORK").unwrap();
            std::fs::write(name_file(&socket), "GINGER\n").unwrap();
            forget_name(&socket).unwrap();
            assert_eq!(shown_name(&socket).as_deref(), Some("CORIANDER_CLOVE"));
            forget_name(&socket).unwrap();
        });
    }

    /// #1572: the name `:name` gives a session outlives the runtime
    /// directory's cleanup. On macOS that directory is in `$TMPDIR`, whose
    /// cleanup (`dirhelper`) removes a regular file nobody has read for three
    /// days and leaves the socket; a session that ran that long without an
    /// upgrade came back from one under its address, restoring nothing.
    #[test]
    fn a_sessions_name_outlives_the_runtime_directorys_cleanup() {
        let state = tempfile::tempdir().unwrap();
        let runtime = tempfile::tempdir().unwrap();
        crate::state::with_state_root(state.path(), || {
            let socket = runtime.path().join("CORIANDER_CLOVE.sock");
            let _jar = std::os::unix::net::UnixListener::bind(&socket).unwrap();
            write_name(&socket, "GENERAL_WORK").unwrap();
            for entry in std::fs::read_dir(runtime.path()).unwrap() {
                let entry = entry.unwrap();
                if entry.file_type().unwrap().is_file() {
                    std::fs::remove_file(entry.path()).unwrap();
                }
            }
            assert!(socket.exists(), "the cleanup leaves the socket");
            assert_eq!(shown_name(&socket).as_deref(), Some("GENERAL_WORK"));
        });
    }

    #[test]
    fn a_session_name_fits_only_when_its_socket_can_be_bound() {
        let sessions = Path::new("/run/u/spyc/sessions");
        assert_eq!(
            socket_in(sessions, "CORIANDER_CLOVE").unwrap(),
            sessions.join("CORIANDER_CLOVE.sock")
        );
        let long = "A".repeat(120);
        let err = socket_in(sessions, &long).unwrap_err().to_string();
        assert!(err.contains("too long"), "{err}");
        // The limit is the path's, not the name's: a name that fits one
        // directory doesn't fit a deeper one.
        let deep = PathBuf::from("/").join("d".repeat(90));
        assert!(socket_in(&deep, "CORIANDER_CLOVE").is_err());
    }

    #[test]
    fn a_panes_jar_is_never_spycs_own() {
        let sessions = Path::new("/run/u/spyc/sessions");
        for socket in [
            "/run/u/spyc/jars/0a1b2c3d4e5f6a7b.sock",
            "/run/u/spyc/sessions/deeper/X.sock",
            "/run/u/spyc/X.sock",
            "/run/u/spyc/sessions/X.lock",
            "/run/u/spyc/sessions/.sock",
            "/elsewhere/sessions/X.sock",
        ] {
            assert_eq!(
                own_jar_socket(Path::new(socket), sessions),
                None,
                "{socket}"
            );
        }
    }
}
