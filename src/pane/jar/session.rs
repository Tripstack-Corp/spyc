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
use super::refused::unreadable_lock;

pub use super::refused::{CantTell, NameTaken};

/// How long spyc waits on its own jar at start before it reads the jar's lock
/// again: past the longest a jar is silent, parked for an upgrade (asserted
/// in `super`). A jar whose lock is held is waited for however long it is
/// silent (#1923).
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
        let socket = self.socket.clone();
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
                        Err(e) => {
                            // The client rule closed the connection (SPYC-TRAP
                            // `jar-client-rule`): no terminal is reached through it.
                            if let Some(met) = spyc_jar::client::met_in(&e) {
                                attached.store(false, Ordering::SeqCst);
                                eprintln!("spyc: own jar {}: {met}", socket.display());
                                wake();
                            }
                            return;
                        }
                    }
                }
            });
        match spawned {
            Ok(_) => {
                crate::spyc_debug!(
                    "own jar: linked as the program of {}",
                    self.socket.display()
                );
            }
            Err(e) => crate::spyc_debug!("own jar: no watcher: {e:#}"),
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
    read_lock_named(sessions, name, own).map(|(state, _)| state)
}

/// What the session jars going by a name say of a spyc running in one: one
/// does, none does, or none was found to and the one named didn't answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpycNamed {
    Runs,
    RunsNone,
    Unanswered(PathBuf),
}

/// Whether a session jar in `sessions` going by `name`, other than this
/// spyc's own at `own`, holds its lock for a spyc that runs: the one a
/// handover gives its session to (#2037). One holding its program's exit,
/// or naming a pid no process runs as, runs none; one whose program's start
/// can't be read is taken to run one; one not answering says neither (#2225).
pub fn runs_spyc_named(sessions: &Path, name: &str, own: Option<&Path>) -> SpycNamed {
    let mut unanswered = None;
    let held = locks_named(sessions, name, own)
        .into_iter()
        .filter(|(state, _)| *state == spyc_jar::lock::LockState::Held);
    for (_, socket) in held {
        match program_ended(&socket) {
            Some(false) => return SpycNamed::Runs,
            Some(true) => {}
            None => unanswered = unanswered.or(Some(socket)),
        }
    }
    unanswered.map_or(SpycNamed::RunsNone, SpycNamed::Unanswered)
}

/// Whether a session jar in `sessions` going by `name`, other than this
/// spyc's own at `own`, holds its lock: read without asking any jar.
pub fn held_named(sessions: &Path, name: &str, own: Option<&Path>) -> bool {
    locks_named(sessions, name, own)
        .iter()
        .any(|(state, _)| *state == spyc_jar::lock::LockState::Held)
}

/// The first session jar in `sessions` going by `name` whose lock can be
/// read, with what it says ([`lock_named`]).
fn read_lock_named(
    sessions: &Path,
    name: &str,
    own: Option<&Path>,
) -> Option<(spyc_jar::lock::LockState, PathBuf)> {
    locks_named(sessions, name, own).into_iter().next()
}

/// Every session jar in `sessions` going by `name` whose lock can be read, each
/// once (#2245), in the order the directory lists them, with what its lock says.
fn locks_named(
    sessions: &Path,
    name: &str,
    own: Option<&Path>,
) -> Vec<(spyc_jar::lock::LockState, PathBuf)> {
    use spyc_jar::lock::LockState;
    if super::place::trusted_dir(sessions).is_err() {
        return Vec::new();
    }
    let own = own.and_then(Path::file_name);
    let mut seen = std::collections::HashSet::new();
    std::fs::read_dir(sessions)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|e| {
            let file = e.file_name().into_string().ok()?;
            let address = [".sock.lock", ".sock", ".name"]
                .iter()
                .find_map(|suffix| file.strip_suffix(suffix))?;
            Some(sessions.join(format!("{address}.sock")))
        })
        .filter(|socket| seen.insert(socket.clone()))
        .filter(|socket| socket.file_name() != own)
        .filter(|socket| shown_name(socket).as_deref() == Some(name))
        .map(|socket| (spyc_jar::lock::state(&socket), socket))
        .filter(|(state, _)| *state != LockState::Unknown)
        .collect()
}

/// Whether the session jar at `socket` goes by `name`: its shown name or
/// its address.
pub fn goes_by(socket: &Path, name: &str) -> bool {
    shown_name(socket).as_deref() == Some(name)
        || socket
            .file_stem()
            .is_some_and(|stem| stem == OsStr::new(name))
}

/// Whether the program of the jar at `socket` has ended, on evidence: the
/// jar holds its exit, or no process runs as the pid it names. The jar is
/// asked on each side of the read of that pid's start: it keeps the exit
/// only once it has reaped the program, and only then can the pid be
/// another process's. `None` when the jar doesn't answer the first time.
fn program_ended(socket: &Path) -> Option<bool> {
    ended_by(
        || super::place::describe(socket).ok(),
        crate::proc_group::start_of,
    )
}

/// [`program_ended`], the jar's answer read by `describe` (`None` when it
/// doesn't answer) and a process's start by `start_of`.
fn ended_by(
    describe: impl Fn() -> Option<Vec<(String, String)>>,
    start_of: impl Fn(u32) -> crate::proc_group::Start,
) -> Option<bool> {
    let exit = |fields: &[(String, String)]| fields.iter().any(|(k, _)| k == "exit");
    let before = describe()?;
    if exit(&before) {
        return Some(true);
    }
    let gone = before
        .iter()
        .find(|(k, _)| k == "program_pid")
        .and_then(|(_, v)| v.parse::<u32>().ok())
        .filter(|pid| *pid != 0)
        .is_some_and(|pid| start_of(pid) == crate::proc_group::Start::Gone);
    Some(gone || describe().is_some_and(|after| exit(&after)))
}

mod own_link;

#[cfg(test)]
use own_link::link;
pub use own_link::link_own;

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
    crate::state::private::read_to_string(file)
        .ok()
        .and_then(|s| crate::state::session_names::normalize(s.trim()))
}

/// The sockets of the sessions that go by `name` whose tokens are kept in
/// `tokens` (#1848): a session renamed with `:name` keeps its socket's
/// address, so its token is found by the name kept for that address.
pub fn sockets_named(tokens: &Path, name: &str) -> Vec<PathBuf> {
    let Ok(entries) = crate::state::private::list(tokens) else {
        return Vec::new();
    };
    let sessions = this_users_sessions();
    entries
        .into_iter()
        .filter_map(|e| e.name.to_str().map(String::from))
        .filter(|stem| !stem.starts_with('.'))
        .map(|stem| sessions.join(format!("{stem}.sock")))
        .filter(|socket| shown_name(socket).as_deref() == Some(name))
        .collect()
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
    let Some(file) = name_path(socket) else {
        anyhow::bail!("no state directory for the session's name");
    };
    // Its draft is `tempfile`'s, hidden, so the sweep reads no address in it.
    crate::state::private::write(&file, format!("{name}\n").as_bytes())
        .with_context(|| format!("write {}", file.display()))?;
    // An older spyc's name beside the socket is this session's no longer.
    let _ = std::fs::remove_file(name_file(socket));
    crate::handover_fault::wrote(crate::handover_fault::Wrote::Name);
    Ok(())
}

/// Forget the name the session at `socket` went by, wherever it was kept.
pub(super) fn forget_name(socket: &Path) -> anyhow::Result<()> {
    for file in name_path(socket).into_iter().chain([name_file(socket)]) {
        match crate::state::private::remove(&file) {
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
    if name_path(socket).is_none_or(|kept| crate::state::private::look(&kept).is_ok()) {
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
    let Some(entries) = names_dir().and_then(|dir| crate::state::private::list(&dir).ok()) else {
        return 0;
    };
    entries
        .into_iter()
        .filter_map(|e| e.name.to_str().map(String::from))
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

/// What a session jar's start tells, and asks, the one who asked for it
/// while it waits.
pub trait StartNotes {
    /// Another start holds the lock every start in the sessions directory
    /// takes ([`starting`]): this one waits for it. Told once.
    fn waiting(&mut self) {}
    /// Its jar hasn't answered after `secs` s, and the start waits on.
    /// Told once.
    fn slow(&mut self, _secs: u64) {}
    /// Whether the one who asked has stopped waiting.
    fn stopped(&mut self) -> bool {
        false
    }
}

/// A closure is told of a wait for another start, and nothing else.
impl<F: FnMut()> StartNotes for F {
    fn waiting(&mut self) {
        self();
    }
}

/// [`start`], telling `notes` what the start waits for, so the user can be
/// told, and asking it whether the user still waits.
pub fn start_noting(
    place: Option<super::place::Place>,
    name: &str,
    argv: Vec<String>,
    cwd: &Path,
    size: (u16, u16),
    notes: impl StartNotes,
) -> anyhow::Result<PathBuf> {
    let place = match place {
        Some(place) => place,
        None => super::place::Place::for_this_user()?,
    };
    start_in(&place, name, (argv, cwd), size, notes)
}

/// [`start`], with the jar and its directories `place` names.
pub(super) fn start_in(
    place: &super::place::Place,
    name: &str,
    (argv, cwd): (Vec<String>, &Path),
    (rows, cols): (u16, u16),
    mut notes: impl StartNotes,
) -> anyhow::Result<PathBuf> {
    let sessions = place.prepare_sessions()?;
    let socket = socket_in(&sessions, name)?;
    // Held until the jar is bound, or its start given up: a second start of
    // the name then finds the first's jar there.
    let _starting = starting(&sessions, place.hold.saturating_mul(2), &mut notes)?;
    clear_for(&socket, name)?;
    // Refused for a token another machine's session of this name keeps
    // (#1848), before anything of that session's is touched.
    super::tokens::not_anothers(place, &socket)?;
    // A name the last session at this address went by isn't this one's.
    forget_name(&socket)?;
    // What the token file held: a starter that skipped the start lock may
    // have kept its jar's there, and bound first.
    let prior = super::tokens::found(place, &socket);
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
    // Under the state root, run through its held handle, and only this
    // user's own file no one else can write (`state::private::run_path`).
    let binary = crate::state::private::run_path(&place.binary)
        .with_context(|| format!("start {}", place.binary.display()))?;
    // Its standard error, where a jar that refuses to run says why: a file
    // with no name, never a pipe, since a jar that runs outlives this start.
    let errors = crate::state::private::nameless_file().context("make the jar's error file")?;
    // Only its start and that file, of spyc's descriptors (#1614).
    let command = tied(
        spyc_jar::spawn::Spawn::new(&binary)
            .arg0(format!("spyc-jar {name}"))
            .args(["--wire", &spyc_jar::proto::VERSION.to_string()])
            .stdin(input)
            .stderr(errors.try_clone().context("hand the jar its error file")?),
    );
    let mut jar = crate::fork_lock::forking(|| command.spawn())
        .with_context(|| format!("start {}", place.binary.display()))?;
    // Its point is the caller's (`detach.jar-started`, `move.jar-started`),
    // once this returns with the jar live.
    crate::handover_fault::wrote(crate::handover_fault::Wrote::SessionJar);
    let own = Own {
        pid: jar.id(),
        start: crate::proc_group::read_of(jar.id()),
        errors,
    };
    let waited = await_own(place, &socket, name, &mut jar, &own, &mut notes);
    if waited.is_err() {
        // Its jar is gone, ended here or of itself: it, and its token, are
        // for no spyc to read, and the handover stays where it is.
        crate::handover_fault::kept();
        if super::tokens::load(place, &socket).as_deref() == Some(&start.token[..]) {
            give_back_token(place, &socket, prior.as_ref());
        }
        crate::handover_fault::kept();
    }
    waited.map(|()| socket)
}

/// Whether the name at `socket` is free for this start's jar, or whose it
/// is (#1742). spyc removes nothing here, whatever the name's lock says (the
/// owner's rulings of 2026-12-10): only the jar holding the name's lock
/// removes a dead socket at it, and only a socket of its own directory,
/// never through a link. A live process holding the name's lock has it. With
/// the lock free, a socket of this user's at the name, in a directory that
/// passes the ownership check, is left for this start's jar to ask once it
/// holds the lock. With no lock file, a socket there is asked now: one that
/// refuses a connection (`ECONNREFUSED`) is a dead jar's, left for this
/// start's jar, and one that answers is a jar's from before the lock: taken.
/// Anything else (a link, a file that isn't a socket, a directory that fails
/// the ownership check, any other answer), or a lock whose holder can't be
/// read, can't be told: neither another session's nor free, and the refusal
/// names the path.
pub(super) fn clear_for(socket: &Path, name: &str) -> anyhow::Result<()> {
    use super::place::Reach;
    use spyc_jar::lock::Holder;
    match spyc_jar::lock::holder(socket) {
        Holder::Held(pid) if crate::proc_group::start_of(pid) != crate::proc_group::Start::Gone => {
            return Err(NameTaken(name.to_string()).into());
        }
        Holder::Unreadable => return Err(unreadable_lock(name, socket)),
        // Never a connection here: a jar ending lets go of its lock a moment
        // before its socket closes, so a socket that still answers then is
        // no one's.
        Holder::Held(_) | Holder::Free => {
            if socket.symlink_metadata().is_err() {
                return Ok(());
            }
            return super::place::trusted(socket).map_err(|e| {
                CantTell::error(
                    name,
                    &format!("{} is there with its lock free ({e:#})", socket.display()),
                )
            });
        }
        Holder::Missing => {}
    }
    if socket.symlink_metadata().is_err() {
        return Ok(());
    }
    match super::place::reach(socket) {
        Reach::Answers => Err(NameTaken(name.to_string()).into()),
        Reach::Refused => Ok(()),
        Reach::Unknown(why) => Err(CantTell::error(
            name,
            &format!(
                "{} is there with no lock beside it, and a connection to it says nothing ({why})",
                socket.display()
            ),
        )),
    }
}

/// The jar a start spawned: its pid and its start, which tell it from a
/// process that took the pid after it, and its standard error.
struct Own {
    pid: u32,
    start: crate::proc_group::Read,
    errors: std::fs::File,
}

/// The most of a jar's standard error a start reads, from its end.
const SAID_READ: u64 = 4096;

/// The most it reads, from its end, when the last [`SAID_READ`] bytes hold
/// no report: a full backtrace (`RUST_BACKTRACE=full`) after a panic's
/// report runs past them.
const SAID_WIDE: u64 = 64 * 1024;

impl Own {
    /// Whether `pid` is this jar.
    fn is(&self, pid: u32) -> bool {
        pid == self.pid && crate::proc_group::read_of(pid) == self.start
    }

    /// Why the jar refused to run, as its standard error last says
    /// ([`super::said::jar_said`]), shown as a client shows a refusal: from
    /// its last [`SAID_READ`] bytes, or its last [`SAID_WIDE`] when those
    /// hold no report and it wrote more, each read from a line's start
    /// ([`Own::tail`]).
    fn said(&self) -> Option<String> {
        let len = self.errors.metadata().ok()?.len();
        let mut tail = self.tail(len, SAID_READ)?;
        if len > SAID_READ && super::said::jar_said(&tail).is_none() {
            tail = self.tail(len, SAID_WIDE)?;
        }
        super::said::jar_said(&tail)
            .map(|said| spyc_jar::clean::shown(&said, spyc_jar::client::SHOWN_AT_MOST))
    }

    /// The jar's standard error, `len` long, from a line's start: all of
    /// it when it is at most one byte over `most`, else what follows the
    /// first line end in its last `most + 1` bytes, so a line that starts
    /// the last `most` is whole. What a read cuts at its start, a line or a
    /// character, is dropped, and a read with no line end in it is all cut:
    /// a report's middle, or a backtrace frame's end.
    fn tail(&self, len: u64, most: u64) -> Option<String> {
        use std::os::unix::fs::FileExt;
        let from = len.saturating_sub(most.saturating_add(1));
        let mut tail = vec![0; usize::try_from(len - from).ok()?];
        self.errors.read_exact_at(&mut tail, from).ok()?;
        let line_start = match tail.iter().position(|&b| b == b'\n') {
            _ if from == 0 => 0,
            Some(newline) => newline + 1,
            None => tail.len(),
        };
        Some(String::from_utf8_lossy(&tail[line_start..]).into_owned())
    }
}

/// When a start says its jar hasn't answered: once, past `after`.
struct Slow {
    began: Instant,
    after: Duration,
    told: bool,
}

impl Slow {
    /// A tab's jar's notice time (`super::START_NOTICE`), or the jar's
    /// hold if that is shorter: the jar's own wait for an owner would end
    /// first.
    fn after(place: &super::place::Place) -> Self {
        Self {
            began: Instant::now(),
            after: super::START_NOTICE.min(place.hold),
            told: false,
        }
    }

    fn tell(&mut self, notes: &mut impl StartNotes) {
        if !self.told && self.began.elapsed() >= self.after {
            self.told = true;
            notes.slow(self.after.as_secs().max(1));
        }
    }
}

/// Wait for this start's own jar to hold the name at `socket` and welcome
/// it, with no time limit (#1742, the owner's ruling: a clock may bound a
/// wait, never conclude a fact). Only facts end it: the jar exited (it
/// didn't start), another live process holds its lock (taken), the holder
/// can't be read (can't tell), or the asker stopped waiting, which ends the
/// jar. `notes` is told when the jar is slow ([`Slow`]).
fn await_own(
    place: &super::place::Place,
    socket: &Path,
    name: &str,
    jar: &mut spyc_jar::spawn::Child,
    own: &Own,
    notes: &mut impl StartNotes,
) -> anyhow::Result<()> {
    use spyc_jar::lock::Holder;
    let mut slow = Slow::after(place);
    loop {
        if let Some(status) = jar.try_wait().context("wait for spyc-jar")? {
            return Err(super::welcome::didnt_start(name, status, own.said()));
        }
        if notes.stopped() {
            return Err(stop_own(jar, name));
        }
        match spyc_jar::lock::holder(socket) {
            Holder::Held(pid) if own.is(pid) => {
                // A jar takes its lock before it binds: a socket at the name
                // is its own, or another's there before it or bound without
                // the lock, which the welcome tells apart. Its connection
                // never waits, so another's whose backlog is full doesn't
                // keep the start from asking whether to stop.
                if socket.symlink_metadata().is_ok()
                    && let Some(welcomed) = welcome((socket, name), jar, own, (notes, &mut slow))
                {
                    return welcomed;
                }
            }
            Holder::Held(pid)
                if crate::proc_group::start_of(pid) != crate::proc_group::Start::Gone =>
            {
                end_own(jar);
                return Err(NameTaken(name.to_string()).into());
            }
            Holder::Unreadable => {
                end_own(jar);
                return Err(unreadable_lock(name, socket));
            }
            Holder::Held(_) | Holder::Free | Holder::Missing => {}
        }
        slow.tell(notes);
        std::thread::sleep(START_POLL);
    }
}

/// The welcome of this start's own jar, bound at `socket`, taken on one
/// connection, tried without waiting until it is made, and waited on, while
/// the jar runs and the asker waits; `None` when the jar ended or the asker
/// stopped first, or that connection ended with neither, to look again.
fn welcome(
    (socket, name): (&Path, &str),
    jar: &mut spyc_jar::spawn::Child,
    own: &Own,
    (notes, slow): (&mut impl StartNotes, &mut Slow),
) -> Option<anyhow::Result<()>> {
    let got = super::place::connect_asking(socket, spyc_jar::proto::Role::Lookup, &[], || {
        slow.tell(notes);
        matches!(jar.try_wait(), Ok(None)) && !notes.stopped()
    });
    let (client, _) = got.ok()?;
    // SPYC-TRAP(session-bound-by-its-own-jar): the jar at the name is this
    // start's only when the kernel says the end it reached is the jar this
    // start spawned; else a starter that skipped the lock bound it first,
    // and its token is its own.
    Some(match client.peer_pid() {
        Ok(pid) if pid == own.pid => Ok(()),
        Ok(_) => {
            end_own(jar);
            Err(NameTaken(name.to_string()).into())
        }
        Err(e) => {
            end_own(jar);
            Err(CantTell::error(
                name,
                &format!("its jar's pid can't be read ({e})"),
            ))
        }
    })
}

/// End this start's own jar, by the pid it was spawned with, and reap it.
fn end_own(jar: &mut spyc_jar::spawn::Child) {
    let _ = jar.kill();
    let _ = jar.wait();
}

/// The asker stopped waiting: end this start's own jar, and say so.
fn stop_own(jar: &mut spyc_jar::spawn::Child, name: &str) -> anyhow::Error {
    let pid = jar.id();
    end_own(jar);
    anyhow::anyhow!("stopped waiting for {name}'s jar, and ended it (pid {pid})")
}

/// `spawn`, tied to the test process, so a test's jar ends once its test
/// has (`crate::test_jars`). Called inside the start's statement, so the
/// handover guard reads that as the session jar's start.
#[cfg(test)]
fn tied(spawn: spyc_jar::spawn::Spawn) -> spyc_jar::spawn::Spawn {
    spawn.env(crate::test_jars::LIFELINE, crate::test_jars::lifeline())
}

/// `spawn` as it is: only a test's jar is tied.
#[cfg(not(test))]
const fn tied(spawn: spyc_jar::spawn::Spawn) -> spyc_jar::spawn::Spawn {
    spawn
}

/// Put back what the token file of the jar at `socket` held before a start
/// wrote its own there, `prior`, exactly as it was found, its owner record
/// included: none, or another starter's, which comes back naming whoever it
/// named. A starter that skips the start lock and saves between that read
/// and this write loses its token here; that race is not handled.
fn give_back_token(
    place: &super::place::Place,
    socket: &Path,
    prior: Option<&super::tokens::Found>,
) {
    let _ = super::tokens::put_back(place, socket, prior);
}

/// The lock file every session jar's start in a sessions directory takes.
const STARTING: &str = "starting.lock";

/// Take the lock every session jar's start in `sessions` holds from the look
/// at its name to its jar bound there (#1742), waiting up to `wait` for
/// another start to finish, and telling `notes` once when it does: two
/// starts of one name at once each found it free, and each took the jar that
/// bound first for its own. A `flock`, so two starts in one process exclude
/// each other as two processes do. A lock replaced while held (set aside as
/// open to others, or linked twice) lets a second start in, and the bind
/// decides.
fn starting(
    sessions: &Path,
    wait: Duration,
    notes: &mut impl StartNotes,
) -> anyhow::Result<std::fs::File> {
    use rustix::fs::{FlockOperation, flock};
    let at = sessions.join(STARTING);
    // Through `state::private`: made `0600`, never opened through a link,
    // a FIFO refused at once, and never emptied. A `flock` needs no read
    // access.
    let file = crate::state::private::open_file(&at, rustix::fs::OFlags::empty())
        .with_context(|| format!("open {}", at.display()))?;
    let until = Instant::now() + wait;
    let mut told = false;
    loop {
        match flock(&file, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => return Ok(file),
            Err(rustix::io::Errno::WOULDBLOCK) if Instant::now() < until => {
                if !told {
                    told = true;
                    notes.waiting();
                }
                std::thread::sleep(START_POLL);
            }
            Err(rustix::io::Errno::WOULDBLOCK) => anyhow::bail!(
                "stopped waiting after {} s for another session's jar to start; nothing was started, and the name stays",
                wait.as_secs()
            ),
            Err(e) => return Err(e).with_context(|| format!("lock {}", at.display())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A critical kind version 1 doesn't know, for the session jar link's test.
    const LATER_KIND: u8 = 251;

    /// What has [`the_session_jar_link_meets_a_later_kind_alone`] run its case.
    const ALONE: &str = "SPYC_TEST_SESSION_LINK_MEETS_A_LATER_KIND";

    /// #1801: spyc in its own session jar links to it as its program. A jar
    /// that sends a critical kind version 1 doesn't know on that link ends it
    /// visibly, under the client rule: spyc is woken, no terminal reads as
    /// attached, and spyc's standard error names the kind.
    #[test]
    fn a_session_jar_link_meeting_an_unknown_critical_kind_ends_visibly() {
        use crate::fork_lock::Fork as _;
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "pane::jar::session::tests::the_session_jar_link_meets_a_later_kind_alone",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(ALONE, "1")
            .fork_output()
            .unwrap();
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(said.contains("1 passed"), "the link's half: {said}");
        assert!(
            said.lines()
                .any(|l| l.starts_with("spyc:") && l.contains(&format!("kind {LATER_KIND}"))),
            "spyc's standard error doesn't name the kind its session jar sent: {said}"
        );
    }

    /// The link's half of
    /// [`a_session_jar_link_meeting_an_unknown_critical_kind_ends_visibly`],
    /// in a process of its own, so its parent reads what it says on standard
    /// error.
    #[test]
    #[ignore = "run in a process of its own: its parent reads its standard error"]
    fn the_session_jar_link_meets_a_later_kind_alone() {
        use spyc_jar::proto;
        use std::io::Write as _;
        use std::os::unix::fs::PermissionsExt as _;
        if std::env::var_os(ALONE).is_none() {
            return;
        }
        let state = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let sessions = dir.path().join("s");
        std::fs::create_dir(&sessions).unwrap();
        for private in [dir.path(), sessions.as_path()] {
            std::fs::set_permissions(private, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let socket = sessions.join("LATER_OWN.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let (send, to_send) = std::sync::mpsc::channel::<Vec<u8>>();
        std::thread::spawn(move || {
            let Ok((mut conn, _)) = listener.accept() else {
                return;
            };
            let Ok(Some(Msg::Hello { .. })) = proto::read_msg(&mut conn) else {
                return;
            };
            let welcome = Msg::Welcome {
                version: proto::VERSION,
                child_pid: 0,
                head: 0,
                base: 0,
                rows: 24,
                cols: 80,
            };
            let _ = proto::write_msg(&mut conn, &welcome);
            let Ok(Some(Msg::Describe)) = proto::read_msg(&mut conn) else {
                return;
            };
            let fields = vec![("owner".to_string(), "connected".to_string())];
            let _ = proto::write_msg(&mut conn, &Msg::Description { fields });
            for bytes in to_send {
                let _ = conn.write_all(&bytes);
            }
        });
        let mut own = crate::state::with_state_root(state.path(), || link(&socket)).unwrap();
        assert!(
            own.attached(),
            "premise: the jar said a terminal is attached"
        );
        let wakes = Arc::new(AtomicU64::new(0));
        let woke = Arc::clone(&wakes);
        own.watch(move || {
            woke.fetch_add(1, Ordering::SeqCst);
        });
        send.send(vec![0, 0, 0, 2, LATER_KIND, proto::CRITICAL])
            .unwrap();
        // The watcher's thread holds `wake`, and `woke` with it, until it ends.
        let mut patience = crate::patience::Patience::new("the session jar link's watcher to end");
        while Arc::strong_count(&wakes) > 1 {
            patience.tick(|| {
                format!(
                    "{} wake(s), attached() {}",
                    wakes.load(Ordering::SeqCst),
                    own.attached()
                )
            });
            std::thread::sleep(Duration::from_millis(5));
        }
        let (woken, attached) = (wakes.load(Ordering::SeqCst), own.attached());
        assert!(
            woken == 1 && !attached,
            "the session jar link ended on kind {LATER_KIND} and spyc wasn't told: {woken} \
             wake(s), attached() {attached}"
        );
        drop(send);
    }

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

    /// #1848: a session jar's start at an address whose token a spyc on
    /// another process table keeps is refused before it touches anything of
    /// that session's: the name it goes by stays, as its token does.
    #[test]
    fn a_start_at_another_tables_address_leaves_that_sessions_name() {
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
            let token = crate::state::sessions::elsewhere::token(
                &place.tokens,
                &socket,
                b"the other spyc's",
            );
            write_name(&socket, "GENERAL_WORK").unwrap();
            let started = start_in(
                &place,
                "CORIANDER_CLOVE",
                (vec!["/bin/true".into()], runtime.path()),
                (24, 80),
                || {},
            );
            assert!(started.is_err(), "a start replaced another table's token");
            assert_eq!(
                shown_name(&socket).as_deref(),
                Some("GENERAL_WORK"),
                "the other table's session lost its name"
            );
            assert_eq!(std::fs::read(&token).unwrap(), b"the other spyc's");
        });
    }

    /// A place in `dir`, tokens under `state`, whose jar refuses to run: it
    /// exits at once, before it takes its lock.
    fn refusing_jar(dir: &Path, state: &Path) -> super::super::place::Place {
        let jar = dir.join("refusing-jar");
        crate::fork_lock::write_program(&jar, "#!/bin/sh\nexit 1\n").unwrap();
        super::super::place::Place {
            binary: jar,
            dirs: vec![dir.join("spyc"), dir.join("spyc").join("jars")],
            tokens: state.join("jar-tokens"),
            hold: Duration::from_secs(5),
            repaint_hold: Duration::from_secs(1),
        }
    }

    /// The token file, and its owner record, of the jar at `socket` in the
    /// tokens directory `tokens`.
    fn token_files(tokens: &Path, socket: &Path) -> (PathBuf, PathBuf) {
        let stem = socket.file_stem().unwrap();
        let owners = tokens.parent().unwrap().join("jar-token-owners");
        (tokens.join(stem), owners.join(stem))
    }

    /// #1742: a failed start leaves the token it found as it found it, its
    /// owner record included. One an older spyc kept, with no owner
    /// recorded, comes back with none.
    #[test]
    fn a_failed_start_leaves_a_token_kept_with_no_owner_without_one() {
        let state = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        crate::state::with_state_root(state.path(), || {
            let place = refusing_jar(dir.path(), state.path());
            let socket = socket_in(&place.prepare_sessions().unwrap(), "CORIANDER_CLOVE").unwrap();
            let (token, owner) = token_files(&place.tokens, &socket);
            super::super::tokens::save(&place, &socket, b"an older spyc's").unwrap();
            std::fs::remove_file(&owner).unwrap();
            let started = start(
                Some(place),
                "CORIANDER_CLOVE",
                vec!["/bin/sh".into()],
                dir.path(),
                (24, 80),
            );
            assert!(
                started.is_err(),
                "premise: a jar that won't run starts nothing"
            );
            assert_eq!(
                std::fs::read(&token).unwrap(),
                b"an older spyc's",
                "a failed start didn't put back the token it found"
            );
            assert!(
                owner.symlink_metadata().is_err(),
                "a failed start left an owner record for a token kept with none"
            );
        });
    }

    /// #1742: a token another machine's spyc keeps, which a starter that
    /// skipped the start lock saved after this start looked, comes back from
    /// a failed start still naming that machine, never this one.
    #[test]
    fn a_failed_starts_give_back_leaves_another_machines_owner_record() {
        use crate::proc_group::table::Whereabouts;
        let state = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        crate::state::with_state_root(state.path(), || {
            let place = refusing_jar(dir.path(), state.path());
            let socket = socket_in(&place.prepare_sessions().unwrap(), "CORIANDER_CLOVE").unwrap();
            crate::state::sessions::elsewhere::token(&place.tokens, &socket, b"the other spyc's");
            let (token, owner) = token_files(&place.tokens, &socket);
            let theirs = std::fs::read(&owner).unwrap();
            let prior = super::super::tokens::found(&place, &socket);
            // This start's own save over it: its token, its owner this table.
            std::fs::write(&token, b"this start's").unwrap();
            let here = serde_json::to_vec(&crate::proc_group::table::here()).unwrap();
            std::fs::write(&owner, here).unwrap();
            give_back_token(&place, &socket, prior.as_ref());
            assert_eq!(
                std::fs::read(&token).unwrap(),
                b"the other spyc's",
                "premise: the token came back"
            );
            assert_eq!(
                crate::state::sessions::elsewhere::token_owner(&place.tokens, &socket),
                Some(Whereabouts::Elsewhere),
                "the token came back naming this machine, not the one that keeps it"
            );
            assert_eq!(
                std::fs::read(&owner).unwrap(),
                theirs,
                "its owner record changed"
            );
        });
    }

    /// A sessions directory's place in `dir`, tokens under `state`, whose
    /// jar stops with its lock taken and its socket not yet bound (a debug
    /// build's `lock-taken` pause point) until the test opens, then closes,
    /// the FIFO `dir/lock-taken`; the jar's pid is in `dir/jar-pid`. A
    /// start there waits `hold` for its jar to bind.
    fn held_at_lock_taken(dir: &Path, state: &Path, hold: Duration) -> super::super::place::Place {
        use crate::fork_lock::Fork as _;
        assert!(
            std::process::Command::new("mkfifo")
                .arg(dir.join("lock-taken"))
                .fork_status()
                .unwrap()
                .success()
        );
        let held = dir.join("held-jar");
        crate::fork_lock::write_program(
            &held,
            format!(
                "#!/bin/sh\necho $$ > '{dir}/jar-pid'\nSPYC_JAR_PAUSE=lock-taken SPYC_JAR_PAUSE_DIR='{dir}' exec '{jar}' \"$@\"\n",
                dir = dir.display(),
                jar = super::super::test_dir::built_jar().display()
            ),
        )
        .unwrap();
        super::super::place::Place {
            binary: held,
            dirs: vec![dir.join("spyc"), dir.join("spyc").join("jars")],
            tokens: state.join("jar-tokens"),
            hold,
            repaint_hold: Duration::from_secs(1),
        }
    }

    /// #1742: a jar takes its lock before it binds its socket, so for a moment
    /// its lock is held with no socket at the name. That is this start's own
    /// jar still starting, not another session's bound there: a start whose
    /// jar is held at that moment (a debug build's `lock-taken` pause point)
    /// until the one who asked stops waiting is never refused as `NameTaken`,
    /// which sends a `^d` to another name and leaves this one to the next
    /// spyc.
    #[test]
    fn a_start_whose_jar_holds_its_lock_before_binding_is_not_refused_as_taken() {
        let state = tempfile::tempdir().unwrap();
        let dir = super::super::test_dir::TestDir::new("sl");
        crate::state::with_state_root(state.path(), || {
            let place = held_at_lock_taken(dir.path(), state.path(), Duration::from_secs(2));
            let socket = socket_in(&place.prepare_sessions().unwrap(), "CORIANDER_CLOVE").unwrap();
            let started = start_in(
                &place,
                "CORIANDER_CLOVE",
                (vec!["/bin/sh".into()], dir.path()),
                (24, 80),
                StopAfterLockedLooks(socket, 0),
            );
            let err = started.expect_err("its jar never bound, so the start has none");
            assert!(
                err.downcast_ref::<NameTaken>().is_none(),
                "its own jar, its lock held before its socket was bound, was read as another session's: {err:#}"
            );
        });
    }

    /// Notes whose asker stops waiting only once the jar's lock at the socket
    /// has read held at more than three of the start's looks, and the count
    /// of those looks: a start that stopped at the first would never read its
    /// own jar's lock held with no socket bound. Nothing lets a jar at
    /// `lock-taken` go.
    struct StopAfterLockedLooks(PathBuf, u32);

    impl StartNotes for StopAfterLockedLooks {
        fn stopped(&mut self) -> bool {
            if spyc_jar::lock::state(&self.0) == spyc_jar::lock::LockState::Held {
                self.1 += 1;
            }
            self.1 > 3
        }
    }

    /// #1742: a jar that dies with its lock taken, before it binds, lets its
    /// lock go, and the start waiting for it ends there as not started
    /// rather than waiting on for a jar that is gone. No writer ever opens the jar's `lock-taken` FIFO,
    /// so from the moment its lock reads held until it is killed, the jar is
    /// held at that point, its socket unbound. Its hold is far past the hang
    /// guard, so only the jar's end can end the start.
    #[test]
    fn a_start_whose_jar_dies_before_binding_ends_as_not_started() {
        use spyc_jar::lock::{LockState, state as lock_state};
        let state = tempfile::tempdir().unwrap();
        let dir = super::super::test_dir::TestDir::new("sd");
        let place = held_at_lock_taken(dir.path(), state.path(), Duration::from_secs(3600));
        let socket = socket_in(&place.prepare_sessions().unwrap(), "CORIANDER_CLOVE").unwrap();
        let started = {
            let (state, cwd) = (state.path().to_path_buf(), dir.path().to_path_buf());
            std::thread::spawn(move || {
                crate::state::with_state_root(&state, || {
                    start(
                        Some(place),
                        "CORIANDER_CLOVE",
                        vec!["/bin/sh".into()],
                        &cwd,
                        (24, 80),
                    )
                    .map_err(|e| (e.downcast_ref::<NameTaken>().is_some(), format!("{e:#}")))
                })
            })
        };
        crate::patience::until(
            "the jar to hold its lock at lock-taken, or the start to end",
            START_POLL,
            || started.is_finished() || lock_state(&socket) == LockState::Held,
        );
        if !started.is_finished() {
            let pid: i32 = std::fs::read_to_string(dir.path().join("jar-pid"))
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            rustix::process::kill_process(
                rustix::process::Pid::from_raw(pid).unwrap(),
                rustix::process::Signal::KILL,
            )
            .unwrap();
        }
        crate::patience::until("the start to end", START_POLL, || started.is_finished());
        let (taken, why) = started
            .join()
            .unwrap()
            .expect_err("its jar died before it bound, so the start has none");
        assert!(
            !taken,
            "a jar gone before it bound was read as another session's: {why}"
        );
        assert!(why.contains("didn't start"), "{why}");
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

    /// Refuter round 3's l5: a start lock made open to others, or linked
    /// twice, while one start holds it is set aside by the next start, which
    /// goes past it. Two starts both past the lock: the bind decides, and
    /// never do both count one jar as their own.
    #[test]
    fn two_starts_past_a_start_lock_replaced_while_held_never_own_one_jar() {
        use rustix::fs::{FlockOperation, OFlags, flock};
        use rustix::io::Errno;
        use std::os::unix::fs::PermissionsExt as _;
        let mut seen = Vec::new();
        for how in ["kept", "made 0666 while held", "linked twice while held"] {
            let state = tempfile::tempdir().unwrap();
            let dir = super::super::test_dir::TestDir::new("r5");
            let slow = dir.path().join("slow-jar");
            crate::fork_lock::write_program(
                &slow,
                format!(
                    "#!/bin/sh\necho $$ >> '{}/jar-pids'\nsleep 2\nexec '{}' \"$@\"\n",
                    dir.path().display(),
                    super::super::test_dir::built_jar().display()
                ),
            )
            .unwrap();
            let place = super::super::place::Place {
                binary: slow,
                dirs: vec![
                    dir.path().join("spyc"),
                    dir.path().join("spyc").join("jars"),
                ],
                tokens: state.path().join("jar-tokens"),
                hold: Duration::from_secs(30),
                repaint_hold: Duration::from_secs(1),
            };
            let lock = place.prepare_sessions().unwrap().join(STARTING);
            let start_one = |place: super::super::place::Place| {
                let (state, cwd) = (state.path().to_path_buf(), dir.path().to_path_buf());
                std::thread::spawn(move || {
                    crate::state::with_state_root(&state, || {
                        start(
                            Some(place),
                            "CORIANDER_CLOVE",
                            vec!["/bin/sh".into()],
                            &cwd,
                            (24, 80),
                        )
                        .map_err(|e| format!("{e:#}"))
                    })
                })
            };
            let first = start_one(place.clone());
            let held = || match crate::state::private::open_file(&lock, OFlags::empty()) {
                Ok(f) => {
                    flock(&f, FlockOperation::NonBlockingLockExclusive) == Err(Errno::WOULDBLOCK)
                }
                Err(_) => false,
            };
            crate::patience::until("the first start to hold the start lock", START_POLL, || {
                first.is_finished() || held()
            });
            match how {
                "made 0666 while held" => {
                    let open = std::fs::Permissions::from_mode(0o666);
                    std::fs::set_permissions(&lock, open).unwrap();
                }
                "linked twice while held" => {
                    std::fs::hard_link(&lock, dir.path().join("second-link")).unwrap();
                }
                _ => {}
            }
            let second = start_one(place);
            let ended = [first, second].map(|started| {
                crate::patience::until("a start to end", START_POLL, || started.is_finished());
                started.join().unwrap()
            });
            let pids = dir.path().join("jar-pids");
            let pids = std::fs::read_to_string(pids).unwrap_or_default();
            for pid in pids.lines().filter_map(|p| p.trim().parse().ok()) {
                if let Some(pid) = rustix::process::Pid::from_raw(pid) {
                    let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
                }
            }
            seen.push(format!("{how}: {ended:?}"));
            assert_eq!(
                ended.iter().filter(|e| e.is_ok()).count(),
                1,
                "two starts past a start lock {how} didn't leave the name to one: {seen:#?}"
            );
        }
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

    /// A start's own jar, its standard error holding `errors`.
    fn own_with(errors: &str) -> Own {
        use std::io::Write as _;
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(errors.as_bytes()).unwrap();
        let pid = std::process::id();
        Own {
            pid,
            start: crate::proc_group::read_of(pid),
            errors: file,
        }
    }

    /// Rust's report of a panic before the jar runs, then a backtrace as
    /// `RUST_BACKTRACE=full` writes it, at least `bytes` long in all.
    fn panic_then_frames(bytes: usize) -> String {
        use std::fmt::Write as _;
        let mut errors = String::from(
            "thread 'main' panicked at crates/spyc-jar/src/pause.rs:40:9:\na panic at lock-taken\nstack backtrace:\n",
        );
        let mut frame = 0;
        while errors.len() < bytes {
            write!(
                errors,
                "  {frame:>3}:     0x55d0c3a1b2c4 - std::rt::lang_start_internal::h0123456789abcdef\n                               at /rustc/0123456789abcdef/library/std/src/rt.rs:195:17\n"
            )
            .unwrap();
            frame += 1;
        }
        errors
    }

    /// Refuter round 4's q7: a panic's report followed by more than
    /// [`SAID_READ`] bytes of its backtrace's frames is read from further
    /// back, and the start shows the panic, not a frame.
    #[test]
    fn a_panic_whose_backtrace_runs_past_the_first_read_is_shown() {
        let errors = panic_then_frames(2 * usize::try_from(SAID_READ).unwrap());
        assert_eq!(
            own_with(&errors).said().as_deref(),
            Some("panicked at crates/spyc-jar/src/pause.rs:40:9: a panic at lock-taken"),
            "a panic before a backtrace longer than the first read isn't what the start shows"
        );
    }

    /// A panic whose backtrace runs past even the furthest read shows how
    /// the jar exited alone: never one of its frames.
    #[test]
    fn a_panic_whose_backtrace_runs_past_every_read_shows_no_frame() {
        let errors = panic_then_frames(1 << 20);
        assert_eq!(
            own_with(&errors).said(),
            None,
            "a start shows a backtrace's frame as what the jar said"
        );
    }

    /// Backtrace frames as `RUST_BACKTRACE=full` writes them, then a blank
    /// line: `bytes` long in all.
    fn frames_of(bytes: usize) -> String {
        let frame = "  12:     0x55d0c3a1b2c4 - std::rt::lang_start_internal::h0123456789abcdef\n";
        let mut out = frame.repeat((bytes - 1) / frame.len());
        out.push_str(&" ".repeat(bytes - 1 - out.len()));
        out.push('\n');
        out
    }

    /// Refuter round 3's s1: a report the furthest read starts inside shows
    /// whole or not at all, never a fragment of it: a panic's message
    /// without where it panicked, an assertion's last line, or an error's
    /// cause without its path.
    #[test]
    fn a_report_cut_by_the_furthest_read_shows_no_fragment() {
        let wide = usize::try_from(SAID_WIDE).unwrap();
        let reports = [
            "thread 'main' panicked at crates/spyc-jar/src/pause.rs:40:9:\na panic at lock-taken\nstack backtrace:\n",
            "thread 'main' panicked at crates/spyc-jar/src/lock.rs:12:5:\nassertion `left == right` failed: the lock's mode\n  left: 420\n right: 384\nstack backtrace:\n",
            "Error: open /run/spyc/sessions/CORIANDER_CLOVE.lock\n\nCaused by:\n    Permission denied (os error 13)\n\nStack backtrace:\n",
        ];
        let mut bad = Vec::new();
        for report in reports {
            for k in 0..report.len() + 2 {
                let errors = format!("{report}{}", frames_of(wide + k - report.len()));
                assert_eq!(errors.len(), wide + k);
                let said = own_with(&errors).said();
                let ok = said
                    .as_deref()
                    .is_none_or(|s| s.starts_with("panicked at ") || s.starts_with("open /run"));
                if !ok {
                    bad.push(format!("k={k}: {said:?}"));
                }
            }
        }
        assert!(
            bad.is_empty(),
            "a report cut by the furthest read showed a fragment: {bad:?}"
        );
    }

    /// Refuter round 3's s2: standard error of only a backtrace's frames, in
    /// each form Rust writes them, shows nothing of them at any length.
    #[test]
    fn stderr_of_only_frames_shows_nothing() {
        use std::fmt::Write as _;
        let header = "thread 'main' panicked at crates/spyc-jar/src/pause.rs:40:9:\na panic at lock-taken\nstack backtrace:\n";
        let mut bad = Vec::new();
        let sizes = [64, 200, 4095, 4097, 9000, 65535, 65537, 70000, 1 << 20];
        for n in sizes {
            let two = panic_then_frames(n + header.len())[header.len()..].to_string();
            let mut std_bt = String::new();
            let mut i = 0;
            while std_bt.len() < n {
                write!(
                    std_bt,
                    "  {i:>2}: anyhow::error::<impl anyhow::Error>::msg\n             at /home/u/.cargo/registry/src/anyhow-1.0.100/src/error.rs:83:36\n"
                )
                .unwrap();
                i += 1;
            }
            for (what, errors) in [
                ("one-line", frames_of(n)),
                ("two-line", two),
                ("std::backtrace", std_bt),
            ] {
                let said = own_with(&errors).said();
                if said.is_some() {
                    bad.push(format!("{what} {n}: {said:?}"));
                }
            }
        }
        assert!(bad.is_empty(), "stderr of only frames showed: {bad:#?}");
    }

    /// Refuter round 3's s3: a character a read cuts at its start is never
    /// shown broken (U+FFFD).
    #[test]
    fn a_character_cut_at_a_reads_start_is_never_shown_broken() {
        let mut bad = Vec::new();
        let euros = "€".repeat(30_000);
        let report = format!("{euros}\nError: refused at /PARSLEY_SAGE\n");
        let cases = [
            ("no line end", euros.clone()),
            ("a report after", report),
            ("a long report", format!("Error: {euros}\n")),
            ("a long line after a newline", format!("first\n{euros}")),
        ];
        for (what, errors) in cases {
            let said = own_with(&errors).said();
            if said.as_deref().is_some_and(|s| s.contains('\u{FFFD}')) {
                bad.push(format!("{what}: {said:?}"));
            }
        }
        assert!(
            bad.is_empty(),
            "a read that cut a character showed it broken: {bad:?}"
        );
    }

    /// A report whose head line starts exactly where the furthest read
    /// starts is whole in it, and shown.
    #[test]
    fn a_report_whose_head_starts_the_furthest_read_is_shown() {
        let wide = usize::try_from(SAID_WIDE).unwrap();
        let report = panic_then_frames(wide - 200);
        let lead = "x".repeat(100);
        let errors = format!("{lead}\n{report}{}", frames_of(wide - report.len()));
        let head = errors.len() - wide;
        assert!(
            errors[head..].starts_with("thread 'main' panicked at ")
                && errors[..head].ends_with('\n'),
            "premise: the furthest read starts at the panic's first line"
        );
        assert_eq!(
            own_with(&errors).said().as_deref(),
            Some("panicked at crates/spyc-jar/src/pause.rs:40:9: a panic at lock-taken"),
            "a report whose head line starts the furthest read wasn't shown"
        );
    }

    /// The head of Rust's report of a panic at a debug build's fault point.
    const HEAD: &str = "thread 'main' panicked at crates/spyc-jar/src/pause.rs:40:9:\n";

    /// Rust's hint to set `RUST_BACKTRACE`, the end of its report of a panic
    /// when it isn't set.
    const HINT: &str =
        "note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n";

    /// A panic whose message has a line that starts `Error: `, as
    /// `panic!("Error: {e}")` writes, is shown as the panic: where it
    /// panicked and its message, never an `Error: ` report with Rust's hint
    /// or a backtrace's frames after it.
    #[test]
    fn an_error_line_in_a_panics_message_is_the_panics() {
        let ours = "Error: the flags aren't this version's\n";
        let with_error = |errors: &str| errors.replacen("a panic at lock-taken\n", ours, 1);
        let shown =
            "panicked at crates/spyc-jar/src/pause.rs:40:9: Error: the flags aren't this version's";
        let cases = [
            ("hint", format!("{HEAD}{ours}{HINT}")),
            ("full", with_error(&panic_then_frames(4000))),
            ("wide", with_error(&panic_then_frames(30_000))),
        ];
        let mut bad = Vec::new();
        for (what, errors) in &cases {
            let said = own_with(errors).said();
            if said.as_deref() != Some(shown) {
                bad.push(format!("{what}: {said:?}"));
            }
        }
        assert!(
            bad.is_empty(),
            "a panic whose message starts a line with Error: wasn't shown as the panic: {bad:#?}"
        );
    }

    /// An `Error: ` report whose cause starts `Error: ` is shown whole, from
    /// the error that names the path: `anyhow` indents its causes, and only
    /// a line's first column opens a report.
    #[test]
    fn an_error_cause_that_starts_error_is_its_reports() {
        let errors = concat!(
            "Error: open /run/spyc/sessions/CORIANDER_CLOVE.lock\n\n",
            "Caused by:\n    Error: refused by the validator\n"
        );
        assert_eq!(
            own_with(errors).said().as_deref(),
            Some("open /run/spyc/sessions/CORIANDER_CLOVE.lock: Error: refused by the validator"),
            "an Error report whose cause starts with Error: wasn't shown whole"
        );
    }

    /// An `Error: ` report's causes lose their numbers only when they are
    /// `anyhow`'s numbered list, each carrying its index from 0: a lone
    /// cause that starts with digits keeps them, and so does a list with a
    /// line at a cause's own indent and no number.
    #[test]
    fn a_causes_digits_go_only_with_anyhows_numbered_list() {
        let cases = [
            ("    404: not found\n", "outer: 404: not found"),
            ("    0: a\n    1: b\n", "outer: a: b"),
            ("    0: a\n    2: b\n", "outer: 0: a: 2: b"),
            ("    0: a\n    b\n    1: c\n", "outer: 0: a: b: 1: c"),
        ];
        let mut bad = Vec::new();
        for (causes, shown) in cases {
            let errors = format!("Error: outer\n\nCaused by:\n{causes}");
            let said = own_with(&errors).said();
            if said.as_deref() != Some(shown) {
                bad.push(format!("{causes:?}: {said:?}"));
            }
        }
        assert!(bad.is_empty(), "a report's causes were shown as: {bad:#?}");
    }

    /// A lone cause is never numbered by `anyhow`, which numbers a list of
    /// two or more, so one whose own text starts `0: ` keeps it.
    #[test]
    fn a_lone_cause_that_starts_0_keeps_it() {
        let errors = concat!(
            "spyc-jar: a line before the report\n",
            "Error: outer\n\nCaused by:\n    0: the first\n"
        );
        assert_eq!(
            own_with(errors).said().as_deref(),
            Some("outer: 0: the first")
        );
    }

    /// A cause of `anyhow`'s numbered list that runs over lines (its later
    /// lines more indented, with no number) is one cause, its lines joined
    /// with a space, and the list still loses its numbers.
    #[test]
    fn a_numbered_cause_over_lines_is_one_cause() {
        let errors = concat!(
            "Error: start the jar\n\nCaused by:\n    0: read /x/config\n",
            "    1: bad toml at line 3\n         | x =\n         | ^ expected a value\n"
        );
        assert_eq!(
            own_with(errors).said().as_deref(),
            Some("start the jar: read /x/config: bad toml at line 3 | x = | ^ expected a value")
        );
    }

    /// A panic whose message holds an `anyhow` error's `{:?}` (an `.expect`
    /// on an `anyhow::Result`) shows the same whatever `RUST_BACKTRACE` is:
    /// with `1` or `full`, `anyhow`'s `Stack backtrace:` and its frames,
    /// inside the panic's message, are never shown.
    #[test]
    fn a_panic_on_an_anyhow_error_never_shows_its_backtrace() {
        let report = concat!(
            "spyc-jar: a line before the report\n\n",
            "thread 'main' (4242) panicked at crates/spyc-jar/src/cli.rs:140:10:\n",
            "the lock opens: open /run/x.lock\n\nCaused by:\n    Permission denied (os error 13)\n"
        );
        let hint = concat!(
            "note: run with `RUST_BACKTRACE=1` ",
            "environment variable to display a backtrace\n"
        );
        let one = concat!(
            "\nStack backtrace:\n   0: <anyhow::Error>::new::<core::io::error::Error>\n",
            "             at /usr/local/cargo/registry/src/anyhow-1.0.105/src/backtrace.rs:10:14\n",
            "   1: spyc_jar::cli::main\n             at ./crates/spyc-jar/src/cli.rs:140:10\n",
            "stack backtrace:\n   0: __rustc::rust_begin_unwind\n",
            "             at /rustc/0ef1bc386/library/std/src/panicking.rs:676:5\n",
            "note: Some details are omitted, run with `RUST_BACKTRACE=full` ",
            "for a verbose backtrace.\n"
        );
        let full = concat!(
            "\nStack backtrace:\n   0: std::backtrace_rs::backtrace::libunwind::trace\n",
            "             at /rustc/0ef1bc386/library/std/src/../../backtrace/src/",
            "backtrace/libunwind.rs:117:9\n",
            "   1: spyc_jar::cli::main\n             at ./crates/spyc-jar/src/cli.rs:140:10\n",
            "stack backtrace:\n",
            "   0:     0x55d5c0a1b2c3 - std::backtrace_rs::backtrace::libunwind::trace::h0f1e2\n",
            "   1:     0x55d5c0a1b4d5 - spyc_jar::cli::main::h4b5a6978\n"
        );
        let shown = own_with(&format!("{report}{hint}")).said();
        let at = "panicked at crates/spyc-jar/src/cli.rs:140:10: the lock opens";
        assert!(
            shown.as_deref().is_some_and(|s| s.starts_with(at)),
            "{shown:?}"
        );
        for (bt, frames) in [("1", one), ("full", full)] {
            assert_eq!(
                own_with(&format!("{report}{frames}")).said(),
                shown,
                "RUST_BACKTRACE={bt}: a panic on an anyhow error showed anyhow's backtrace"
            );
        }
    }

    /// A line that only looks like a report's head opens none: an `Error: `
    /// that isn't at a line's start, `Error:` with no space, a `panicked`
    /// line without ` at `.
    #[test]
    fn a_line_that_only_looks_like_a_head_opens_no_report() {
        for errors in [
            "  Error: open /run/x.lock\n",
            "\tError: open /run/x.lock\n",
            "spyc-jar: a line\n    Error: open /run/x.lock\n",
            "Error:open /run/x.lock\n",
            "thread 'main' panicked\nboom\n",
            "thread 'main' panicked: boom\n",
        ] {
            assert_eq!(own_with(errors).said(), None, "{errors:?}");
        }
    }

    /// A blank line in a panic's message is inside the panic: what follows
    /// it is shown.
    #[test]
    fn a_blank_line_in_a_panics_message_is_the_messages() {
        let errors = concat!(
            "thread 'main' panicked at crates/spyc-jar/src/cli.rs:142:9:\nfirst\n\nsecond\n",
            "note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n"
        );
        assert_eq!(
            own_with(errors).said().as_deref(),
            Some("panicked at crates/spyc-jar/src/cli.rs:142:9: first: second")
        );
    }

    /// `anyhow` numbers ten and more causes right-aligned (`   10: `); every
    /// number goes.
    #[test]
    fn anyhows_ten_and_more_causes_lose_their_numbers() {
        use std::fmt::Write as _;
        let mut errors = String::from("Error: level 0\n\nCaused by:\n");
        for n in 0..10 {
            writeln!(errors, "{n:>5}: level {}", n + 1).unwrap();
        }
        errors.push_str("   10: Permission denied (os error 13)\n");
        let mut want: Vec<String> = (0..=10).map(|n| format!("level {n}")).collect();
        want.push("Permission denied (os error 13)".to_string());
        assert_eq!(own_with(&errors).said(), Some(want.join(": ")));
    }

    /// A tab's start and a session's name a jar that exits 75 in the same
    /// words, with this wire version, and give the same hint to check
    /// spyc's installation.
    #[test]
    fn a_tab_and_a_session_say_wire_75_in_the_same_words() {
        use super::super::welcome::{CHECK_INSTALL, didnt_start, jar_ended, wire_not_spoken};
        use std::os::unix::process::ExitStatusExt as _;
        let status = std::process::ExitStatus::from_raw(spyc_jar::cli::WIRE_NOT_SERVED << 8);
        let tab = format!("{:#}", jar_ended(status));
        let session = format!("{:#}", didnt_start("CORIANDER_CLOVE", status, None));
        for words in [wire_not_spoken(), CHECK_INSTALL.to_string()] {
            assert!(
                tab.contains(&words) && session.contains(&words),
                "{words:?}: tab: {tab}; session: {session}"
            );
        }
        let version = spyc_jar::proto::VERSION.to_string();
        assert!(wire_not_spoken().ends_with(&version));
    }

    /// A read that starts inside a line drops it whole, even where the read
    /// starts at an `Error: ` in it: what follows a cut is no report's head.
    #[test]
    fn a_line_a_read_cuts_at_an_error_in_it_shows_nothing() {
        let wide = usize::try_from(SAID_WIDE).unwrap();
        let line = "the validator said: Error: open /run/spyc/sessions/CORIANDER_CLOVE.lock\n";
        let at = line.find("Error: ").unwrap();
        let errors = format!("{line}{}", frames_of(wide + 1 - (line.len() - at)));
        assert!(
            errors[errors.len() - wide - 1..].starts_with("Error: open "),
            "premise: the furthest read starts at the Error: inside the line"
        );
        assert_eq!(
            own_with(&errors).said(),
            None,
            "a read cut at an Error: inside a line showed it as a report"
        );
    }

    /// A read with no line end in it that starts past the file's start is
    /// all cut, even where it starts at an `Error: `.
    #[test]
    fn a_read_with_no_line_end_that_starts_at_an_error_shows_nothing() {
        let wide = usize::try_from(SAID_WIDE).unwrap();
        let errors = format!("{}Error: {}", "x".repeat(100), "y".repeat(wide + 1 - 7));
        assert!(
            errors[errors.len() - wide - 1..].starts_with("Error: "),
            "premise: the furthest read starts at the Error:"
        );
        assert_eq!(
            own_with(&errors).said(),
            None,
            "a read with no line end showed the Error: it starts at"
        );
    }

    /// The report that starts last is shown: a panic after an `Error: `
    /// report is the panic, never one of the error's causes, and an `Error: `
    /// report after a panic's is the error.
    #[test]
    fn the_report_that_starts_last_is_shown() {
        let panic = format!("{HEAD}a panic at lock-taken\n{HINT}");
        let panicked = "panicked at crates/spyc-jar/src/pause.rs:40:9: a panic at lock-taken";
        let cases = [
            (format!("Error: outer\n{panic}"), panicked),
            (format!("{panic}Error: outer\n"), "outer"),
        ];
        for (errors, shown) in &cases {
            assert_eq!(
                own_with(errors).said().as_deref(),
                Some(*shown),
                "{errors:?}"
            );
        }
    }

    /// A panic's message runs to Rust's own end of its report alone: a line
    /// of the message that starts `note:` is the message's.
    #[test]
    fn a_note_line_in_a_panics_message_is_the_messages() {
        let errors = format!("{HEAD}first\nnote: run with care\n{HINT}");
        let shown = "panicked at crates/spyc-jar/src/pause.rs:40:9: first: note: run with care";
        assert_eq!(
            own_with(&errors).said().as_deref(),
            Some(shown),
            "a note: line in a panic's message ended it"
        );
    }

    /// An `Error: ` report runs to `anyhow`'s `Stack backtrace:`: its
    /// backtrace is never shown with it.
    #[test]
    fn an_error_reports_backtrace_is_never_shown() {
        let errors = concat!(
            "Error: open /run/spyc/sessions/CORIANDER_CLOVE.lock\n\nCaused by:\n",
            "    Permission denied (os error 13)\n\nStack backtrace:\n",
            "   0: anyhow::error::<impl anyhow::Error>::msg\n",
            "             at /home/u/.cargo/registry/src/anyhow-1.0.100/src/error.rs:83:36\n"
        );
        assert_eq!(
            own_with(errors).said().as_deref(),
            Some("open /run/spyc/sessions/CORIANDER_CLOVE.lock: Permission denied (os error 13)"),
            "an Error report's backtrace was shown with it"
        );
    }

    /// The start lock is opened through `state::private`: a link planted at
    /// its path is refused, and the start with it, never followed to make or
    /// open a file where it leads.
    #[test]
    fn a_link_at_the_start_lock_is_refused_and_its_target_left() {
        let state = tempfile::tempdir().unwrap();
        let dir = super::super::test_dir::TestDir::new("ll");
        let elsewhere = dir.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        let target = elsewhere.join("planted");
        crate::state::with_state_root(state.path(), || {
            let place = super::super::place::Place {
                binary: dir.path().join("no-jar"),
                dirs: vec![
                    dir.path().join("spyc"),
                    dir.path().join("spyc").join("jars"),
                ],
                tokens: state.path().join("jar-tokens"),
                hold: Duration::from_secs(2),
                repaint_hold: Duration::from_secs(1),
            };
            let lock = place.prepare_sessions().unwrap().join(STARTING);
            std::os::unix::fs::symlink(&target, &lock).unwrap();
            let started = start(
                Some(place),
                "CORIANDER_CLOVE",
                vec!["/bin/sh".into()],
                dir.path(),
                (24, 80),
            );
            assert!(
                target.symlink_metadata().is_err(),
                "a start opened its lock through the link at {}: it made {}",
                lock.display(),
                target.display()
            );
            let err = started.expect_err("a start whose lock is a link starts nothing");
            assert!(
                format!("{err:#}").contains(STARTING),
                "a start refused at its lock didn't name it: {err:#}"
            );
            assert!(
                lock.symlink_metadata()
                    .is_ok_and(|m| m.file_type().is_symlink()),
                "the link at the start lock was removed"
            );
        });
    }

    /// A read that starts inside a line drops what it cut of it: a cut frame
    /// (`x405a00 - main`) is never shown as what the jar said.
    #[test]
    fn a_read_that_starts_inside_a_line_never_shows_what_it_cut() {
        let cut = "  36:           0x405a00 - main\n";
        let at = cut.find("x405a00").unwrap();
        let wide = usize::try_from(SAID_WIDE).unwrap();
        // The furthest read starts at `at` in `cut`, past a panic's report.
        let errors = format!(
            "{}{cut}{}",
            panic_then_frames(8192),
            frames_of(wide - (cut.len() - at))
        );
        assert!(
            errors[errors.len() - wide..].starts_with("x405a00 - main\n"),
            "premise: the furthest read starts inside the cut frame"
        );
        assert_eq!(
            own_with(&errors).said(),
            None,
            "a start shows the cut end of the line its read starts inside"
        );
    }

    /// A read with no line end in it that starts past the file's start is
    /// all cut: a last line too long for any read (refuter round 4's q3)
    /// shows the jar's exit alone.
    #[test]
    fn a_read_with_no_line_end_in_it_shows_nothing() {
        let errors = "x".repeat(2 * usize::try_from(SAID_WIDE).unwrap());
        assert_eq!(
            own_with(&errors).said(),
            None,
            "a start shows a line too long for any read, cut"
        );
    }

    fn says(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    }

    /// #2037: a session jar naming a program no process runs as (a zombie
    /// too, by its start's read) runs no spyc, though it holds no exit yet:
    /// it reaps the program before it keeps the exit.
    #[test]
    fn a_session_jar_naming_a_gone_program_runs_no_spyc() {
        use crate::proc_group::Start;
        let running = says(&[("program_pid", "4242")]);
        assert_eq!(
            ended_by(|| Some(running.clone()), |_| Start::Gone),
            Some(true),
            "a jar naming a pid no process runs as was read as running its spyc"
        );
        assert_eq!(
            ended_by(|| Some(running.clone()), |_| Start::At(1)),
            Some(false),
            "a jar whose program runs was read as ended"
        );
        assert_eq!(
            ended_by(|| Some(says(&[("program_pid", "0")])), |_| Start::Gone),
            Some(false),
            "a jar naming no program was read as ended"
        );
        // #2225: a jar that doesn't answer says neither.
        assert_eq!(
            ended_by(|| None, |_| Start::Gone),
            None,
            "a jar that doesn't answer was read as ended, or as running its spyc"
        );
    }

    /// #2037: the jar is asked again after its program's start is read, and
    /// an exit it holds by then ends the program: it keeps the exit only
    /// once it has reaped the program, so the pid read may be another
    /// process's.
    #[test]
    fn a_session_jar_holding_its_programs_exit_when_asked_again_runs_no_spyc() {
        use crate::proc_group::Start;
        let answers = std::cell::RefCell::new(
            vec![
                says(&[("program_pid", "4242")]),
                says(&[("program_pid", "4242"), ("exit", "signal 9")]),
            ]
            .into_iter(),
        );
        assert_eq!(
            ended_by(|| answers.borrow_mut().next(), |_| Start::At(1)),
            Some(true),
            "the exit the jar held when asked again was missed"
        );
    }

    /// #2245: a session jar keeps its socket, its lock and its name side by
    /// side, and is one jar: found once, and so asked once, not once for
    /// each of its files.
    #[test]
    fn a_session_jar_is_found_once_for_all_its_files() {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let state = tempfile::tempdir().unwrap();
        let dir = super::super::test_dir::TestDir::new("so");
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let sessions = dir.path().join("s");
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&sessions)
            .unwrap();
        let socket = sessions.join("a1b2.sock");
        let _jar = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        std::fs::write(spyc_jar::lock::path(&socket), "").unwrap();
        std::fs::write(name_file(&socket), "BASIL\n").unwrap();
        let found =
            crate::state::with_state_root(state.path(), || locks_named(&sessions, "BASIL", None));
        assert_eq!(
            found
                .iter()
                .map(|(_, socket)| socket.as_path())
                .collect::<Vec<_>>(),
            vec![socket.as_path()],
            "one session jar was found once for each of its files"
        );
    }
}
