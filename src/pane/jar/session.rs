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
/// plain spyc. [`Stopped`] when the person stopped the wait for a jar that
/// doesn't answer (#1923): spyc then starts nothing.
pub fn link_own() -> Result<Option<OwnJar>, Stopped> {
    let Some(given) = own_session() else {
        return Ok(None);
    };
    // SPYC-TRAP(own-jar-at-given-path): resolved only to compare. The jar is
    // reached where it was bound, at the path it was given: the resolved one
    // can be too long for a socket (`/tmp` is `/private/tmp` on macOS).
    let jar = Named::of(&given);
    match wait_for_link(&given, &jar) {
        Waited::Linked(Ok(own)) => Ok(Some(own)),
        Waited::Linked(Err(e)) => {
            crate::spyc_debug!("own jar: {} won't take this spyc: {e:#}", given.display());
            Ok(None)
        }
        Waited::Stopped(signal) => Err(Stopped {
            line: jar.still_runs(),
            signal,
        }),
    }
}

/// A wait for spyc's own jar that the person stopped with a `^C` or a
/// terminate signal (#1923): the jar is left as it was, and spyc goes having
/// started nothing.
#[derive(Debug)]
pub struct Stopped {
    line: String,
    signal: i32,
}

impl Stopped {
    /// What spyc says as it goes: the jar still runs, and how to reach it.
    pub fn line(&self) -> &str {
        &self.line
    }

    /// The status spyc exits with: the shell's for an end by its signal.
    pub const fn status(&self) -> i32 {
        128 + self.signal
    }
}

/// The session jar as spyc names it on its terminal while it waits for it:
/// its name, through the cleaner a jar's text is shown through, and its pid,
/// spyc's parent, since the jar starts spyc as its program.
struct Named {
    name: String,
    pid: String,
}

impl Named {
    fn of(socket: &Path) -> Self {
        let name = shown_name(socket).unwrap_or_else(|| socket.display().to_string());
        let pid = rustix::process::getppid()
            .map_or_else(|| "unknown".to_string(), |p| p.as_raw_nonzero().to_string());
        Self {
            name: spyc_jar::client::shown(&name),
            pid,
        }
    }

    /// The notice of a wait that has gone on for a `LINK_WAIT`.
    fn waiting(&self) -> String {
        format!(
            "spyc: waiting for its session jar {} (pid {}) to answer; ^C stops waiting",
            self.name, self.pid
        )
    }

    /// The line of a stopped wait.
    fn still_runs(&self) -> String {
        format!(
            "spyc: stopped waiting; session jar {} (pid {}) still runs: spyc attach {} reaches it",
            self.name, self.pid, self.name
        )
    }
}

/// What spyc's wait for its own jar hears: the link's end, or a signal that
/// stops the wait.
enum Heard {
    Linked(anyhow::Result<OwnJar>),
    Stop(i32),
}

/// How spyc's wait for its own jar ended.
enum Waited {
    Linked(anyhow::Result<OwnJar>),
    Stopped(i32),
}

/// [`link`] to the jar at `socket` on a thread of its own, while this one
/// waits for it to end, or for a `^C` or a terminate signal, which stops the
/// wait (#1923). Past the first [`LINK_WAIT`] with neither, spyc says on its
/// terminal that it waits, naming `jar`. Nothing else ends the wait: the
/// link ends when the jar answers, or when its lock is free.
fn wait_for_link(socket: &Path, jar: &Named) -> Waited {
    let (tx, heard) = std::sync::mpsc::channel();
    let stops = StopSignals::hear(tx.clone());
    let to_link = socket.to_path_buf();
    let linking = std::thread::Builder::new()
        .name("own-jar-link".into())
        .spawn(move || {
            let _ = tx.send(Heard::Linked(link(&to_link)));
        });
    let waited = match linking {
        Ok(_) => wait_on(&heard, || eprintln!("{}", jar.waiting())),
        Err(e) => {
            crate::spyc_debug!("own jar: linked on the starting thread: {e:#}");
            Waited::Linked(link(socket))
        }
    };
    drop(stops);
    waited
}

/// What the wait on `heard` ends with: the link's end, or a stop.
/// `notice` runs once, after the first [`LINK_WAIT`] with neither.
fn wait_on(heard: &std::sync::mpsc::Receiver<Heard>, notice: impl FnOnce()) -> Waited {
    use std::sync::mpsc::RecvTimeoutError;
    let first = heard.recv_timeout(LINK_WAIT);
    if matches!(first, Err(RecvTimeoutError::Timeout)) {
        notice();
    }
    let next = match first {
        Ok(heard) => Some(heard),
        Err(RecvTimeoutError::Timeout) => heard.recv().ok(),
        Err(RecvTimeoutError::Disconnected) => None,
    };
    match next {
        Some(Heard::Linked(linked)) => Waited::Linked(linked),
        Some(Heard::Stop(signal)) => Waited::Stopped(signal),
        None => Waited::Linked(Err(anyhow::anyhow!(
            "the link to spyc's own jar ended without a word"
        ))),
    }
}

/// `^C` and a terminate signal heard as a stop of spyc's wait for its own
/// jar while this lives: signal-hook's iterator, on a thread of its own,
/// sends each on the wait's channel, and a SIGTERM meanwhile doesn't end
/// spyc where `terminal` would.
struct StopSignals(signal_hook::iterator::Handle);

impl StopSignals {
    fn hear(tx: std::sync::mpsc::Sender<Heard>) -> Option<Self> {
        use signal_hook::consts::{SIGINT, SIGTERM};
        let mut signals = match signal_hook::iterator::Signals::new([SIGINT, SIGTERM]) {
            Ok(signals) => signals,
            Err(e) => {
                crate::spyc_debug!("own jar: its wait can't be stopped: {e:#}");
                return None;
            }
        };
        let handle = signals.handle();
        let spawned = std::thread::Builder::new()
            .name("own-jar-stop".into())
            .spawn(move || {
                for signal in signals.forever() {
                    let _ = tx.send(Heard::Stop(signal));
                }
            });
        if let Err(e) = spawned {
            crate::spyc_debug!("own jar: its wait can't be stopped: {e:#}");
            handle.close();
            return None;
        }
        crate::terminal::leave_terminate_to_a_wait(true);
        Some(Self(handle))
    }
}

impl Drop for StopSignals {
    fn drop(&mut self) {
        crate::terminal::leave_terminate_to_a_wait(false);
        self.0.close();
    }
}

/// Connect to the jar at `socket` as its program, and ask whether a terminal
/// is attached: the jar says `attached` at once to a program that connects
/// while it has an owner, and its description, asked after, follows that.
///
/// A jar slow to answer is waited for while it lives, its lock not free and
/// the connection open: taken for none, spyc would run as a plain spyc beside
/// the session its jar holds, and start that session's tabs again (#1923).
/// So is one not reached, its socket missing or refusing, while its lock is
/// held (#1982).
fn link(socket: &Path) -> anyhow::Result<OwnJar> {
    use spyc_jar::lock::LockState;
    let alive = || spyc_jar::lock::state(socket) != LockState::Free;
    let (mut client, _) = loop {
        match super::place::connect_while(socket, Role::Program, LINK_WAIT, b"", alive) {
            Ok(linked) => break linked,
            // A held lock is a running jar however its socket fares (#1982):
            // one a cleaner took, which the jar binds again, or one refusing
            // while the jar is stopped with its backlog full (macOS).
            Err(e)
                if e.downcast_ref::<spyc_jar::client::Unreached>().is_some()
                    && spyc_jar::lock::state(socket) == LockState::Held => {}
            Err(e) => return Err(e),
        }
    };
    client.send(&Msg::Describe)?;
    let mut attached = false;
    loop {
        match client.recv(LINK_WAIT)? {
            Some(Msg::Attached) => attached = true,
            Some(Msg::Detached) => attached = false,
            Some(Msg::Description { fields }) => {
                attached |= fields.iter().any(|(k, v)| k == "owner" && v == "connected");
                break;
            }
            None if alive() => {}
            None => anyhow::bail!("the jar didn't describe itself, and its lock is free"),
            Some(_) => {}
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
    use super::place::{SocketState, socket_state};
    let sessions = place.prepare_sessions()?;
    let socket = socket_in(&sessions, name)?;
    // Held until the jar is bound, or its start given up: a second start of
    // the name then finds the first's jar there.
    let _starting = starting(&sessions, place.hold.saturating_mul(2), &mut notes)?;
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
    // Only its start, of spyc's descriptors (#1614).
    // Under the state root, run through its held handle, and only this
    // user's own file no one else can write (`state::private::run_path`).
    let binary = crate::state::private::run_path(&place.binary)
        .with_context(|| format!("start {}", place.binary.display()))?;
    let command = tied(
        spyc_jar::spawn::Spawn::new(&binary)
            .arg0(format!("spyc-jar {name}"))
            .args(["--wire", &spyc_jar::proto::VERSION.to_string()])
            .stdin(input),
    );
    let mut jar = crate::fork_lock::forking(|| command.spawn())
        .with_context(|| format!("start {}", place.binary.display()))?;
    // Its point is the caller's (`detach.jar-started`, `move.jar-started`),
    // once this returns with the jar live.
    crate::handover_fault::wrote(crate::handover_fault::Wrote::SessionJar);
    let until = Instant::now() + place.hold;
    let ours = |token: &[u8]| super::tokens::load(place, &socket).as_deref() == Some(token);
    while !bound(&socket) {
        if Instant::now() >= until || jar.try_wait().is_ok_and(|exit| exit.is_some()) {
            let _ = jar.kill();
            let _ = jar.wait();
            // The jar never came up: it, and its token, are for no spyc to
            // read, and the handover stays where it is.
            crate::handover_fault::kept();
            if ours(&start.token) {
                give_back_token(place, &socket, prior.as_ref());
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
    // this start's only once the kernel says the end a connection there
    // reached is the jar this start spawned; else a starter that skipped the
    // lock bound it first, and its token is its own.
    if !bound_by(&socket, jar.id(), place.hold) {
        let _ = jar.kill();
        let _ = jar.wait();
        crate::handover_fault::kept();
        if ours(&start.token) {
            give_back_token(place, &socket, prior.as_ref());
        }
        crate::handover_fault::kept();
        return Err(NameTaken(name.to_string()).into());
    }
    Ok(socket)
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
            Err(rustix::io::Errno::WOULDBLOCK) => {
                anyhow::bail!("another session's jar is still starting")
            }
            Err(e) => return Err(e).with_context(|| format!("lock {}", at.display())),
        }
    }
}

/// Whether a jar is bound at `socket`: live, and its socket there. A jar
/// takes its lock before it binds, so a held lock with no socket yet is a jar
/// still starting, with nothing at the name to describe it (#1742).
fn bound(socket: &Path) -> bool {
    use super::place::{SocketState, socket_state};
    socket_state(socket) == SocketState::Live && socket.symlink_metadata().is_ok()
}

/// Whether the jar bound at `socket` is the process `pid`, as the kernel
/// recorded the end a connection there reached: nothing is asked of the
/// jar, whose first description may wait on its file system (#1742). False
/// when no connection there is welcomed within `wait`, or its peer's pid
/// can't be read.
fn bound_by(socket: &Path, pid: u32, wait: Duration) -> bool {
    super::place::connect(socket, spyc_jar::proto::Role::Lookup, wait, &[])
        .ok()
        .and_then(|(client, _)| client.peer_pid().ok())
        .is_some_and(|peer| peer == pid)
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
    /// until the start gives up on it is never refused as `NameTaken`, which
    /// sends a `^d` to another name and leaves this one to the next spyc.
    #[test]
    fn a_start_whose_jar_holds_its_lock_before_binding_is_not_refused_as_taken() {
        let state = tempfile::tempdir().unwrap();
        let dir = super::super::test_dir::TestDir::new("sl");
        crate::state::with_state_root(state.path(), || {
            // Nothing lets the jar go: the start gives up on it after this.
            let place = held_at_lock_taken(dir.path(), state.path(), Duration::from_secs(2));
            let started = start_in(
                &place,
                "CORIANDER_CLOVE",
                (vec!["/bin/sh".into()], dir.path()),
                (24, 80),
                || {},
            );
            let err = started.expect_err("its jar never bound, so the start has none");
            assert!(
                err.downcast_ref::<NameTaken>().is_none(),
                "its own jar, its lock held before its socket was bound, was read as another session's: {err:#}"
            );
        });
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

    /// A state root, and a sessions directory, both private, as spyc's are.
    fn private_sessions() -> (tempfile::TempDir, tempfile::TempDir, PathBuf) {
        use std::os::unix::fs::PermissionsExt as _;
        let state = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let sessions = dir.path().join("s");
        std::fs::create_dir(&sessions).unwrap();
        for private in [dir.path(), sessions.as_path()] {
            std::fs::set_permissions(private, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        (state, dir, sessions)
    }

    /// A fake own jar on `listener`: it takes one connection and reads its
    /// hello, says so on `heard`, and once `go` is sent or dropped welcomes
    /// it, reads its `Describe` and says it is owned. The connection stays
    /// open until `keep` is dropped.
    fn fake_own_jar(
        listener: std::os::unix::net::UnixListener,
        heard: std::sync::mpsc::Sender<()>,
        go: std::sync::mpsc::Receiver<()>,
        keep: std::sync::mpsc::Receiver<()>,
    ) {
        use spyc_jar::proto;
        std::thread::spawn(move || {
            let Ok((mut conn, _)) = listener.accept() else {
                return;
            };
            let Ok(Some(Msg::Hello { .. })) = proto::read_msg(&mut conn) else {
                return;
            };
            let _ = heard.send(());
            let _ = go.recv();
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
            let _ = keep.recv();
        });
    }

    /// [`link`] to `socket` on a thread of its own: whether a terminal is
    /// attached, or the link's error.
    fn link_on_a_thread(
        state: &Path,
        socket: &Path,
    ) -> std::thread::JoinHandle<Result<bool, String>> {
        let (state, socket) = (state.to_path_buf(), socket.to_path_buf());
        std::thread::spawn(move || {
            crate::state::with_state_root(&state, || link(&socket))
                .map(|own| own.attached())
                .map_err(|e| format!("{e:#}"))
        })
    }

    /// Past the 20 s spyc once waited to link to its own jar: a lower bound
    /// on a hold, which load only lengthens.
    const PAST_ONE_LINK_WAIT: Duration = Duration::from_secs(25);

    /// #1923: a session jar slow to welcome spyc's link (accepted, its hello
    /// read, then silent past the 20 s spyc once waited), its lock held, is
    /// waited for, and the link is made once it welcomes.
    #[test]
    fn a_session_jar_slow_to_welcome_is_waited_for_while_its_lock_is_held() {
        let (state, _dir, sessions) = private_sessions();
        let socket = sessions.join("SLOW_WELCOME.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let _lock = super::super::client_rule_tests::HeldLock::of(&socket);
        let (heard_tx, heard) = std::sync::mpsc::channel();
        let (go, go_rx) = std::sync::mpsc::channel();
        let (_keep, keep_rx) = std::sync::mpsc::channel::<()>();
        fake_own_jar(listener, heard_tx, go_rx, keep_rx);
        let link = link_on_a_thread(state.path(), &socket);
        crate::patience::until("the link's hello", Duration::from_millis(50), || {
            heard.try_recv().is_ok()
        });
        std::thread::sleep(PAST_ONE_LINK_WAIT);
        let waiting = !link.is_finished();
        go.send(()).unwrap();
        crate::patience::until("the link to end", Duration::from_millis(50), || {
            link.is_finished()
        });
        let linked = link.join().expect("the link's thread");
        assert!(
            linked.is_ok(),
            "a session jar slow to welcome, its lock held, was given up on (still waiting past \
             the hold: {waiting}): {linked:?}"
        );
    }

    /// [`wait_on`] a [`link`] to `socket`, each on a thread of its own, as
    /// spyc's start waits for its own jar: the sender a stop goes on, as a
    /// `^C` does, whether the notice was given, and the wait.
    struct LinkWait {
        stop: std::sync::mpsc::Sender<Heard>,
        noticed: Arc<AtomicBool>,
        wait: std::thread::JoinHandle<Waited>,
    }

    impl LinkWait {
        fn start(state: &Path, socket: &Path) -> Self {
            let (tx, heard) = std::sync::mpsc::channel();
            let (state, socket) = (state.to_path_buf(), socket.to_path_buf());
            let linked = tx.clone();
            std::thread::spawn(move || {
                let own = crate::state::with_state_root(&state, || link(&socket));
                let _ = linked.send(Heard::Linked(own));
            });
            let noticed = Arc::new(AtomicBool::new(false));
            let told = Arc::clone(&noticed);
            let wait =
                std::thread::spawn(move || wait_on(&heard, || told.store(true, Ordering::SeqCst)));
            Self {
                stop: tx,
                noticed,
                wait,
            }
        }

        /// Stop the wait as a `^C` does, and say how it ended.
        fn ctrl_c(self) -> String {
            let _ = self.stop.send(Heard::Stop(signal_hook::consts::SIGINT));
            self.end()
        }

        /// How the wait ended, once it has.
        fn end(self) -> String {
            crate::patience::until("the wait to end", Duration::from_millis(50), || {
                self.wait.is_finished()
            });
            match self.wait.join().expect("the wait's thread") {
                Waited::Linked(Ok(_)) => "linked".to_string(),
                Waited::Linked(Err(e)) => format!("given up: {e:#}"),
                Waited::Stopped(signal) => format!("stopped by signal {signal}"),
            }
        }
    }

    /// #1982 on Linux: the session jar's socket is missing (a cleaner of the
    /// runtime directory took it; the jar binds it again at its next check),
    /// its lock held throughout. spyc's link waits by the lock past the 20 s
    /// it once gave up at, says it waits, and a `^C` stops the wait.
    #[test]
    fn a_missing_socket_beside_a_held_lock_is_waited_for_until_a_ctrl_c() {
        let (state, _dir, sessions) = private_sessions();
        let socket = sessions.join("NO_SOCKET.sock");
        let _lock = super::super::client_rule_tests::HeldLock::of(&socket);
        let waiting = LinkWait::start(state.path(), &socket);
        std::thread::sleep(PAST_ONE_LINK_WAIT);
        let noticed = waiting.noticed.load(Ordering::SeqCst);
        let ended = waiting.ctrl_c();
        assert_eq!(
            ended,
            format!("stopped by signal {}", signal_hook::consts::SIGINT),
            "a session jar whose socket was missing, its lock held, wasn't waited for"
        );
        assert!(noticed, "a wait past the 20 s said nothing");
    }

    /// #1982 on Linux: the session jar's socket refuses (a dead socket file
    /// at its path), its lock held: what macOS answers a stopped jar's full
    /// backlog with. spyc's link waits by the lock past the 20 s it once gave
    /// up at, says it waits, and a `^C` stops the wait.
    #[test]
    fn a_refusing_socket_beside_a_held_lock_is_waited_for_until_a_ctrl_c() {
        let (state, _dir, sessions) = private_sessions();
        let socket = sessions.join("REFUSING.sock");
        drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
        let _lock = super::super::client_rule_tests::HeldLock::of(&socket);
        let waiting = LinkWait::start(state.path(), &socket);
        std::thread::sleep(PAST_ONE_LINK_WAIT);
        let noticed = waiting.noticed.load(Ordering::SeqCst);
        let ended = waiting.ctrl_c();
        assert_eq!(
            ended,
            format!("stopped by signal {}", signal_hook::consts::SIGINT),
            "a session jar whose socket refused, its lock held, wasn't waited for"
        );
        assert!(noticed, "a wait past the 20 s said nothing");
    }

    /// #1923, the jar's end mid-wait, as the link sees it: a session jar
    /// stopped with its socket refusing (what macOS answers a stopped jar's
    /// full backlog with) and its lock held is waited for, and the wait says
    /// so. Then the jar is killed: its lock goes free and its socket file is
    /// left, refusing. The wait ends, given up at the next refused connect,
    /// rather than waiting on.
    #[test]
    fn a_stopped_session_jar_killed_mid_wait_ends_the_wait() {
        let (state, _dir, sessions) = private_sessions();
        let socket = sessions.join("KILLED.sock");
        drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
        let lock = super::super::client_rule_tests::HeldLock::of(&socket);
        let waiting = LinkWait::start(state.path(), &socket);
        crate::patience::until("the wait's notice", Duration::from_millis(50), || {
            waiting.noticed.load(Ordering::SeqCst)
        });
        drop(lock);
        let ended = waiting.end();
        assert!(
            ended.starts_with("given up: ") && ended.contains("Connection refused"),
            "a stopped session jar killed mid-wait: {ended}"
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
}
