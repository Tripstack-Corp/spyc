//! The `spyc-jar` command line, which spyc's `spyc-jar` binary runs.
//!
//! `spyc-jar --wire N [options] < START`
//!
//! `START` is the token, the socket, the program and how it starts
//! ([`Start`]), on standard input, not the command line, which `ps` shows
//! everyone for the jar's whole life: a tab's command may carry a prompt. A
//! starter may name the jar's first argument (`argv[0]`) as it likes, as spyc
//! does with the program's name. After its arguments, and the environment
//! with `--env`, a start may say what the jar holds ([`Start::info_bytes`]),
//! which a jar of an older build reads past.
//!
//! Options, which spyc leaves at their defaults, but for the first two of a jar
//! on another host: `--ring BYTES`, `--window BYTES`, `--deadline-ms N`, `--linger-ms N`,
//! `--linger-ownerless-ms N`. `--env`: the start carries the program's
//! environment after its arguments ([`Start::env_bytes`]), for a jar started
//! through ssh, whose own environment is sshd's. `--detach`: start the jar
//! in a session of its own and exit once it listens, having printed one
//! line, `ready PID INSTANCE` or `failed WHY`, for a starter that can't
//! watch for the socket: `ssh host spyc-jar --wire 1 --detach`.
//!
//! `spyc-jar probe SOCKET` prints `held`, `free` or `none`, what the lock
//! of the jar at `SOCKET` says, for a client that can't read it: one on another
//! host.
//!
//! `--wire N` names the protocol version its starter speaks. A jar that
//! doesn't speak it exits with [`WIRE_NOT_SERVED`] before it reads anything
//! else or starts the program, whatever else the command line says, so a spyc
//! that finds a newer or older `spyc-jar` beside it can tell, and fail the
//! tab rather than start the program another way unasked.
//!
//! `PATH`'s directory must be the user's own, `0700` and not a link, or the
//! jar refuses to run: anyone else who could write there could put a socket
//! of theirs in its place.

use std::ffi::{OsStr, OsString};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::jar;
use crate::state::Config;
use anyhow::{Context, bail};

/// The exit status of a jar asked to start for a wire version it doesn't
/// speak (or for none).
pub const WIRE_NOT_SERVED: i32 = 75;

/// The git commit the running binary was built from, as the binary that
/// calls [`main_built`] knows it; empty when it doesn't say.
pub fn commit() -> &'static str {
    BUILD.get().map_or("", |b| b.0)
}

/// The commit and build time the running binary was built with.
static BUILD: std::sync::OnceLock<(&'static str, &'static str)> = std::sync::OnceLock::new();

/// [`main`], for a binary that knows the commit it was built from (which
/// `describe` gives as `commit`) and when: `build-info` prints both, so spyc
/// can tell its own build's `spyc-jar` from another's.
pub fn main_built(commit: &'static str, built: &'static str) -> anyhow::Result<()> {
    let _ = BUILD.set((commit, built));
    main()
}

/// Run `spyc-jar` with this process's arguments: a subcommand, or a jar.
pub fn main() -> anyhow::Result<()> {
    // Each argument as the OS gave it: a path among them, the binary's own
    // `argv[0]` included, need not be UTF-8 (#1720), and `std::env::args`
    // panics on one that isn't.
    let args: Vec<OsString> = std::env::args_os().collect();
    let arg = |i: usize| args.get(i).map(OsString::as_os_str);
    match arg(1).and_then(OsStr::to_str) {
        Some("pty-child") => {
            let words = args
                .iter()
                .skip(2)
                .map(|a| text(a, "the program's argument"))
                .collect::<anyhow::Result<Vec<String>>>()?;
            crate::pty::child(&words)
        }
        Some("validate-handover") => crate::validation::validate_stdin(),
        Some("resume-handover") => crate::resume::resume(),
        Some("hold-handover") => crate::holder::hold_stdin(),
        #[cfg(debug_assertions)]
        Some("program-events") => program_events(),
        Some("build-info") => {
            let (commit, built) = BUILD.get().copied().unwrap_or(("", ""));
            println!("{commit}\n{built}");
            Ok(())
        }
        Some("describe") => {
            let socket = arg(2).context("usage: spyc-jar describe SOCKET")?;
            for (k, v) in crate::client::describe(Path::new(socket))? {
                println!("{k}: {v}");
            }
            Ok(())
        }
        Some("upgrade") => {
            let (Some(socket), Some(token), Some(binary)) = (arg(2), arg(3), arg(4)) else {
                bail!("usage: spyc-jar upgrade SOCKET TOKEN_FILE BINARY");
            };
            let token = crate::client::read_token_file(Path::new(token))?;
            // A jar takes an absolute path only, named in the frame as text.
            let binary = text(
                std::path::absolute(binary)?.as_os_str(),
                "the binary's path",
            )?;
            upgrade(Path::new(socket), &token, binary)
        }
        Some("probe") => {
            let socket = arg(2).context("usage: spyc-jar probe SOCKET")?;
            println!("{}", probed(crate::lock::state(Path::new(socket))));
            Ok(())
        }
        Some("attach") => {
            let (Some(socket), Some(token)) = (arg(2), arg(3)) else {
                bail!("usage: spyc-jar attach SOCKET TOKEN_FILE");
            };
            let token = crate::client::read_token_file(Path::new(token))?;
            crate::attach::run(Path::new(socket), &token, &|_| false)
        }
        _ => run_jar(&args),
    }
}

/// What `spyc-jar probe SOCKET` prints for a jar's lock: `held` while a jar
/// lives, however busy, `free` once it has gone, and `none` where no lock can
/// be read, which concludes nothing. Run on the jar's host, it tells a busy jar
/// from a gone one where spyc can't read the lock itself: through an ssh
/// forward, which accepts a connection whether or not the jar behind it lives
/// (#2182).
const fn probed(state: crate::lock::LockState) -> &'static str {
    match state {
        crate::lock::LockState::Held => "held",
        crate::lock::LockState::Free => "free",
        crate::lock::LockState::Unknown => "none",
    }
}

/// `arg` as UTF-8 text, or why it can't be: `what` it is.
fn text(arg: &OsStr, what: &str) -> anyhow::Result<String> {
    arg.to_str()
        .map(str::to_string)
        .with_context(|| format!("{what}, {}, isn't UTF-8", arg.display()))
}

/// Start a jar: check the wire version, read the flags and the token, leave
/// the starter's session, bind the socket and run the program.
fn run_jar(all: &[OsString]) -> anyhow::Result<()> {
    crate::clean_slate::close_strays();
    // Before anything else is read: the flags after it are this version's.
    let wire = all
        .iter()
        .position(|a| a == "--wire")
        .and_then(|i| all.get(i + 1))
        .and_then(|v| v.to_str()?.parse::<u16>().ok());
    // A jar speaks every wire version from 1 to its own.
    if !wire.is_some_and(|w| (1..=crate::proto::VERSION).contains(&w)) {
        crate::said::say(format_args!(
            "spyc-jar: speaks wire version {}, asked for {wire:?}",
            crate::proto::VERSION
        ));
        std::process::exit(WIRE_NOT_SERVED);
    }
    // `--detach`: this process only starts the jar, and says how that went.
    if all.iter().any(|a| a == DETACH_FLAG) {
        detach(all);
    }
    // Not in the detached start above: its jar's program gets the umask that
    // one was started with.
    crate::clean_slate::settle();
    crate::pause::prepare();
    keep_children();
    let flags = all
        .iter()
        .skip(1)
        .map(|a| text(a, "a flag"))
        .collect::<anyhow::Result<Vec<String>>>()?;
    // `--env`: the program's environment follows the start's arguments.
    let with_env = flags.iter().any(|f| f == ENV_FLAG);
    // `--ready`: a detached start waits on this jar's ready line.
    let ready = flags.iter().any(|f| f == READY_FLAG);
    let cfg = parse(
        flags
            .into_iter()
            .filter(|f| f != ENV_FLAG && f != READY_FLAG),
    )?;
    let (start, env, info) = read_start(with_env)?;
    let socket =
        std::env::current_dir().map_or_else(|_| start.socket.clone(), |d| d.join(&start.socket));
    // A start that fails once this process holds its socket's lock is
    // written beside the socket, in a directory that is this user's alone.
    // Only the lock's holder writes that record: a start that failed before,
    // as at a live jar's socket, would write into that jar's. A start that
    // found another jar answering there writes nothing either (`Answered`).
    start_jar(cfg, start, (env, info), ready).inspect_err(|e| {
        if crate::lock::taken()
            && !e.is::<Answered>()
            && socket.parent().is_some_and(|d| socket_dir(d).is_ok())
        {
            crate::record::note(
                &socket,
                crate::record::Kind::Failure,
                &format!("didn't start: {e:#}"),
            );
        }
    })
}

/// A start that found another jar answering at its socket. Only a jar that
/// holds no lock there can answer, as a jar from before the lock: this start
/// took the lock, but the record beside the socket is the answering jar's,
/// and this start writes nothing into it.
#[derive(Debug)]
struct Answered(PathBuf);

impl std::fmt::Display for Answered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "a jar is already listening on {}", self.0.display())
    }
}

impl std::error::Error for Answered {}

/// Catch `SIGCHLD`, which the jar's starter may have left ignored: then the
/// kernel reaps the jar's program itself, and the program's exit, which the
/// jar exists to keep, is lost (#1792). A handler that does nothing reaps
/// nothing, as the default doesn't, and signal-hook sets one without
/// `unsafe`; the program's `exec` resets it to the default. A handler that
/// can't be set leaves the jar's wait to fail, which its record says.
fn keep_children() {
    let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let _ = signal_hook::flag::register(signal_hook::consts::SIGCHLD, flag);
}

/// Run a jar from its `start`, its flags in `cfg`.
fn start_jar(
    mut cfg: crate::state::Config,
    start: Start,
    (env, info): (Environment, Info),
    ready: bool,
) -> anyhow::Result<()> {
    (cfg.socket, cfg.cwd, cfg.argv, cfg.env) = (start.socket, start.cwd, start.argv, env);
    // The jar works in `/`: the directory its starter was in, a volume open in
    // one of spyc's columns, can then be ejected while it runs. Its program
    // still starts where it was started, and the socket's path still names the
    // same file.
    // Only a relative path needs the starter's directory, which may be gone
    // by now (a column showing a directory something deleted): spyc names
    // both absolutely, and a jar started without one runs its program in `/`.
    let started_in = std::env::current_dir().ok();
    if cfg.socket.is_relative() {
        cfg.socket = started_in
            .as_ref()
            .context("a relative socket, and the starter's directory is gone")?
            .join(&cfg.socket);
    }
    cfg.cwd = match cfg.cwd {
        Some(dir) if dir.is_relative() => Some(
            started_in
                .as_ref()
                .context("a relative directory, and the starter's directory is gone")?
                .join(dir),
        ),
        Some(dir) => Some(dir),
        None => started_in,
    };
    std::env::set_current_dir("/").context("work in /")?;
    (cfg.rows, cfg.cols, cfg.start_on_owner) = (start.rows, start.cols, start.hold);
    if let Some(linger) = start.exit_linger {
        cfg.linger_after_exit = linger;
    }
    if let Some(dir) = cfg.socket.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        socket_dir(dir)?;
    }
    crate::pause::at("in-session");
    // Before the socket: a jar whose lock is taken is a jar from then on.
    crate::lock::take(&cfg.socket)?;
    // Taking the lock and leaving the starter's session come one right after
    // the other: nothing between them blocks or writes to the terminal, and
    // work that can do either comes before the lock. So a jar that can't
    // leave its session holds the lock, and its record says why it didn't
    // start.
    //
    // Leave the session that started us, so closing that terminal or the end of
    // the spyc that spawned us reaches neither the jar nor its program.
    // A jar that can't leave its session would die with that terminal, which
    // is the one thing it exists not to do, so it refuses to start rather than
    // run in an indeterminate state. (`setsid` fails for a process group
    // leader, such as a job a shell started with `&`.)
    rustix::process::setsid().context(
        "spyc-jar: can't start its own session (started as a process group leader?); refusing to run",
    )?;
    // A debug build's test can stop the jar here: its lock taken, its socket
    // not yet bound.
    crate::pause::at("lock-taken");
    clear_dead_socket(&cfg.socket)?;
    crate::pause::at("stale-removed");
    let listener = UnixListener::bind(&cfg.socket)
        .with_context(|| format!("bind {}", cfg.socket.display()))?;
    std::fs::set_permissions(&cfg.socket, std::fs::Permissions::from_mode(0o600))?;
    if ready {
        say_ready(cfg.instance)?;
    }
    // Its socket there to be reached, and nothing serving it yet.
    crate::pause::at("bound");
    jar::run(cfg, listener, start.token, info)
}

/// The flag of a start that only starts the jar, through ssh (#2182).
const DETACH_FLAG: &str = "--detach";
/// The flag a detached start gives the jar it starts: say when it's ready.
const READY_FLAG: &str = "--ready";

/// `--detach`: start the jar as a child, which leaves this session, and say
/// how that went in one line on standard output: `ready PID INSTANCE` once
/// the jar holds its lock and listens (its pid, and its instance as
/// `describe` gives it), or `failed WHY`; then exit, 0 when the jar is
/// ready, else 1.
///
/// `ssh host spyc-jar …` returns only once every descriptor of its session
/// is closed, and a jar started as its child would keep them, so the jar
/// closes its output and errors once it has said it's ready. A session
/// leader, as sshd makes a command it runs, can't leave its session; the
/// jar, this process's child, can.
///
/// A reader gone before the line, as when the ssh link drops, makes it
/// exit 1 with the jar running on: spyc chose the jar's socket and token,
/// so `probe` and a connect find it.
fn detach(all: &[OsString]) -> ! {
    use std::io::Write;
    let (line, ready) = match start_detached(all) {
        Ok(ready) => (format!("ready {ready}"), true),
        Err(why) => (
            format!(
                "failed {}",
                crate::clean::shown(&why, crate::client::SHOWN_AT_MOST)
            ),
            false,
        ),
    };
    let mut out = std::io::stdout().lock();
    let said = writeln!(out, "{line}").and_then(|()| out.flush()).is_ok();
    if ready && said {
        std::process::exit(0)
    }
    std::process::exit(1)
}

/// Start the jar a detached start names: what its ready line says after
/// `ready `, or why it didn't start.
fn start_detached(all: &[OsString]) -> Result<String, String> {
    use std::io::{Read, Write};
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    let mut start = Vec::new();
    // From ssh, whose end a read that waits can miss (#2582).
    crate::awaited::Awaited(std::io::stdin())
        .take(START_MAX + 1)
        .read_to_end(&mut start)
        .map_err(|e| format!("reading its start from stdin: {e}"))?;
    let exe = std::env::current_exe().map_err(|e| format!("the jar's own binary: {e}"))?;
    let mut cmd = Command::new(exe);
    if let Some(name) = all.first() {
        cmd.arg0(name);
    }
    let mut jar = cmd
        .args(all.iter().skip(1).filter(|a| *a != DETACH_FLAG))
        .arg(READY_FLAG)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("start the jar: {e}"))?;
    // A jar that refused its flags has gone without reading it.
    if let Some(mut input) = jar.stdin.take() {
        let _ = input.write_all(&start);
    }
    let mut said = Vec::new();
    if let Some(output) = jar.stdout.take() {
        let _ = output.take(READY_MAX).read_to_end(&mut said);
    }
    let said = String::from_utf8_lossy(&said);
    if let Some(ready) = said
        .strip_prefix("ready ")
        .and_then(|line| line.strip_suffix('\n'))
        .filter(|line| !line.contains('\n'))
    {
        return Ok(ready.to_string());
    }
    let mut errors = Vec::new();
    if let Some(stderr) = jar.stderr.take() {
        let _ = stderr.take(START_MAX).read_to_end(&mut errors);
    }
    let status = jar.wait().map_err(|e| format!("wait for the jar: {e}"))?;
    let why = why_it_failed(&String::from_utf8_lossy(&errors));
    Err(match status.code() {
        Some(0) => format!("the jar ended before it was ready: {why}"),
        Some(code) => format!("{why} (exit {code})"),
        None => {
            use std::os::unix::process::ExitStatusExt;
            let signal = status.signal().unwrap_or(0);
            format!("the jar was ended by signal {signal}: {why}")
        }
    })
}

/// The most a detached start reads of its jar's ready line.
const READY_MAX: u64 = 256;

/// What a jar that didn't start wrote to its standard error, as one line:
/// its error and each cause, a backtrace left out.
fn why_it_failed(errors: &str) -> String {
    let lines: Vec<&str> = errors
        .lines()
        .map(str::trim)
        .take_while(|l| !l.to_ascii_lowercase().starts_with("stack backtrace"))
        .filter(|l| !l.is_empty() && *l != "Caused by:")
        .map(|l| l.strip_prefix("Error: ").unwrap_or(l))
        .map(|l| {
            l.split_once(": ")
                .filter(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                .map_or(l, |(_, cause)| cause)
        })
        .collect();
    if lines.is_empty() {
        "it said nothing".into()
    } else {
        lines.join(": ")
    }
}

/// `--ready`: say on standard output that this jar holds its lock and
/// listens, `ready PID INSTANCE`, its output and errors first put on
/// `/dev/null`, so the line's end is the end of both for the detached
/// start reading them.
fn say_ready(instance: u64) -> anyhow::Result<()> {
    use std::io::Write;
    let ready = rustix::io::fcntl_dupfd_cloexec(std::io::stdout(), 0).context("keep stdout")?;
    let null = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/null")
        .context("open /dev/null")?;
    rustix::stdio::dup2_stdout(&null).context("stdout to /dev/null")?;
    rustix::stdio::dup2_stderr(&null).context("stderr to /dev/null")?;
    writeln!(
        std::fs::File::from(ready),
        "ready {} {}",
        std::process::id(),
        instance_word(instance)
    )
    .context("say the jar is ready")
}

/// Make way for this jar's socket at `socket`, in the directory
/// [`private_dir`] passed, with the name's lock held (#1742): a socket of this
/// user's there that refuses a connection (`ECONNREFUSED`) is a dead jar's, and
/// is removed. Only the lock's holder removes it, never through a link, and
/// never opens the lock file again: closing any descriptor of it would let go
/// of the lock. Anything else at the path refuses the start, naming it: a jar
/// that answers, or a file that can't be told about.
fn clear_dead_socket(socket: &Path) -> anyhow::Result<()> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let meta = match socket.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e).with_context(|| format!("look at {}", socket.display())),
    };
    let uid = rustix::process::getuid().as_raw();
    if !meta.file_type().is_socket() || meta.uid() != uid {
        bail!(
            "{} is no socket of uid {uid}'s (a link?); it stays, and the jar refuses to run",
            socket.display()
        );
    }
    match crate::client::reach_now(socket) {
        Ok(()) => Err(Answered(socket.to_path_buf()).into()),
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => std::fs::remove_file(socket)
            .with_context(|| format!("remove the dead socket {}", socket.display())),
        Err(e) => bail!(
            "can't tell whether a jar listens on {} ({e}); it stays, and the jar refuses to run",
            socket.display()
        ),
    }
}

/// A jar listens only in a directory that is this user's alone: anyone else
/// who could write there could put their own socket in its place.
fn socket_dir(dir: &std::path::Path) -> anyhow::Result<()> {
    use crate::store::{Untrusted, trust_dir};
    let uid = rustix::process::getuid().as_raw();
    match trust_dir(dir, uid) {
        Ok(()) => Ok(()),
        Err(Untrusted::Unseen(e)) => {
            Err(anyhow::Error::from(e).context(format!("look at {}", dir.display())))
        }
        Err(_) => bail!(
            "spyc-jar: {} must be a directory of uid {uid}'s, mode 0700 and not a link; refusing to run",
            dir.display()
        ),
    }
}

/// The jar's configuration from its flags.
fn parse(mut args: impl Iterator<Item = String>) -> anyhow::Result<Config> {
    let mut cfg = Config {
        socket: PathBuf::new(),
        argv: Vec::new(),
        cwd: None,
        rows: 24,
        cols: 80,
        ring_cap: 4 << 20,
        window: 1 << 20,
        deadline: crate::limits::OWNER_DEADLINE,
        linger_after_exit: EXIT_LINGER,
        linger: None,
        instance: instance(),
        created: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
        start_on_owner: None,
        env: Vec::new(),
    };
    while let Some(a) = args.next() {
        let mut value = |name: &str| args.next().with_context(|| format!("{name} needs a value"));
        match a.as_str() {
            "--wire" => {
                value("--wire")?;
            }
            "--ring" => cfg.ring_cap = value("--ring")?.parse()?,
            "--window" => cfg.window = value("--window")?.parse()?,
            "--deadline-ms" => {
                cfg.deadline = Duration::from_millis(value("--deadline-ms")?.parse()?);
            }
            // End the program after this long with no owner; 0 ends it as soon
            // as its owner goes.
            "--linger-ownerless-ms" => {
                cfg.linger = Some(Duration::from_millis(
                    value("--linger-ownerless-ms")?.parse()?,
                ));
            }
            "--linger-ms" => {
                cfg.linger_after_exit = Duration::from_millis(value("--linger-ms")?.parse()?);
            }
            "--" => bail!("a jar's program goes on its standard input, after its token"),
            other => bail!("unknown argument {other}"),
        }
    }
    // A live owner may be a window plus one read behind, and all of it must
    // stay in the ring, or the log drops bytes the owner was never sent.
    if cfg.window.saturating_add(jar::PTY_READ as u64) > cfg.ring_cap as u64 {
        bail!(
            "a window of {} bytes needs a ring of at least {}, not {}",
            cfg.window,
            cfg.window.saturating_add(jar::PTY_READ as u64),
            cfg.ring_cap
        );
    }
    Ok(cfg)
}

/// The most a jar reads from its standard input: as much as `exec` takes on
/// macOS.
pub const START_MAX: u64 = 1 << 20;

/// What a jar's starter writes to its standard input before closing it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Start {
    /// What every client but a lookup presents; 16 bytes or more.
    pub token: Vec<u8>,
    /// Where the jar listens, an absolute path: its program is handed it.
    pub socket: PathBuf,
    /// Where the program starts; `None` for the jar's own directory.
    pub cwd: Option<PathBuf>,
    /// The PTY's size when the program starts.
    pub rows: u16,
    pub cols: u16,
    /// The program starts when the first owner's `hello` is accepted, and the
    /// jar ends having started nothing if none comes within this long; `None`
    /// starts it at once.
    pub hold: Option<Duration>,
    /// How long the program's output and exit are kept once it has ended,
    /// for an owner that isn't there; `None` for the jar's default.
    /// [`UNTIL_READ`] keeps them until an owner collects the exit.
    pub exit_linger: Option<Duration>,
    /// The program and its arguments.
    pub argv: Vec<String>,
}

/// An exit linger with no end: the output and exit wait for an owner to
/// collect them (a `!` capture's).
pub const UNTIL_READ: Duration = Duration::from_millis(u64::MAX);

impl Start {
    /// The start as bytes: the token, the socket, the directory (empty for
    /// none), rows, columns, the hold and the exit linger in milliseconds
    /// (each empty for none), how many arguments there are, then the
    /// arguments, each ended by a NUL, numbers in decimal. The count tells a
    /// start cut short from a shorter program.
    pub fn encode(&self) -> Vec<u8> {
        use std::os::unix::ffi::OsStrExt;
        let ms = |d: Option<Duration>| d.map(|d| d.as_millis().to_string());
        let (hold, exit_linger) = (ms(self.hold), ms(self.exit_linger));
        let (rows, cols) = (self.rows.to_string(), self.cols.to_string());
        let count = self.argv.len().to_string();
        let head: [&[u8]; 8] = [
            &self.token,
            self.socket.as_os_str().as_bytes(),
            self.cwd.as_ref().map_or(&[], |c| c.as_os_str().as_bytes()),
            rows.as_bytes(),
            cols.as_bytes(),
            hold.as_ref().map_or(&[], |h| h.as_bytes()),
            exit_linger.as_ref().map_or(&[], |l| l.as_bytes()),
            count.as_bytes(),
        ];
        let mut out = Vec::new();
        for field in head
            .into_iter()
            .chain(self.argv.iter().map(String::as_bytes))
        {
            out.extend_from_slice(field);
            out.push(0);
        }
        out
    }

    /// [`Start::encode`]'s bytes, or why they aren't a start: a token under 16
    /// bytes, a socket not absolute, a field without its NUL, a number that
    /// isn't one, fewer arguments than the count says, no program, or an
    /// argument not UTF-8. The start grows at its end, as payloads do: fields
    /// after the last argument, each ended by a NUL, are a later build's, and
    /// read past.
    pub fn parse(input: &[u8]) -> anyhow::Result<Self> {
        Self::parse_fields(input).map(|(start, _)| start)
    }

    /// [`Start::parse`] for a start that carries its program's environment
    /// after its arguments (`--env`): the start and the pairs. The pairs are
    /// [`Start::env_bytes`]'s, and must be there; fields after them are a
    /// later build's, and read past.
    pub fn parse_with_env(input: &[u8]) -> anyhow::Result<(Self, Environment)> {
        let (start, after) = Self::parse_fields(input)?;
        Ok((start, environment(&after)?.0))
    }

    /// The start, its program's environment when `with_env` says it carries
    /// one ([`Start::parse_with_env`]), and what the jar holds
    /// ([`Start::info_bytes`]), which follows the arguments, or the
    /// environment when there is one. A start without that is an older
    /// build's, and holds nothing told; one whose pairs don't read is read
    /// as one without them, since they only name what the jar holds.
    pub fn parse_with_info(
        input: &[u8],
        with_env: bool,
    ) -> anyhow::Result<(Self, Environment, Info)> {
        let (start, after) = Self::parse_fields(input)?;
        let (env, rest) = if with_env {
            environment(&after)?
        } else {
            (Vec::new(), &after[..])
        };
        Ok((start, env, info(rest).unwrap_or_default()))
    }

    /// What a jar holds (`is`, `command`, `label`, …), as its owner would
    /// tell it with `SetInfo`, for a start to carry so the jar knows it
    /// before its program can run (#2230): how many pairs, then each key and
    /// its value, each ended by a NUL, the count in decimal.
    pub fn info_bytes(info: &[(String, String)]) -> Vec<u8> {
        let mut out = info.len().to_string().into_bytes();
        out.push(0);
        for (k, v) in info {
            for field in [k, v] {
                out.extend_from_slice(field.as_bytes());
                out.push(0);
            }
        }
        out
    }

    /// What a start that carries its program's environment has after its
    /// arguments: how many pairs, then each `KEY=VALUE`, each ended by a
    /// NUL, the count in decimal. A key is never empty and holds no `=`.
    pub fn env_bytes(env: &[(OsString, OsString)]) -> Vec<u8> {
        use std::os::unix::ffi::OsStrExt;
        let mut out = env.len().to_string().into_bytes();
        out.push(0);
        for (k, v) in env {
            out.extend_from_slice(k.as_bytes());
            out.push(b'=');
            out.extend_from_slice(v.as_bytes());
            out.push(0);
        }
        out
    }

    /// The start, and the fields after its arguments.
    fn parse_fields(input: &[u8]) -> anyhow::Result<(Self, Vec<&[u8]>)> {
        use std::os::unix::ffi::OsStringExt;
        let number = |field: &[u8], what: &str| -> anyhow::Result<u64> {
            std::str::from_utf8(field)
                .ok()
                .and_then(|f| f.parse().ok())
                .with_context(|| format!("its {what} isn't a number"))
        };
        let mut fields: Vec<&[u8]> = input.split(|&b| b == 0).collect();
        if fields.pop().is_none_or(|last| !last.is_empty()) {
            bail!("its last field has no NUL");
        }
        let [
            token,
            socket,
            cwd,
            rows,
            cols,
            hold,
            exit_linger,
            count,
            rest @ ..,
        ] = fields.as_slice()
        else {
            bail!("it ends before its arguments");
        };
        let token = token.trim_ascii().to_vec();
        if token.len() < 16 {
            bail!("no token (16 bytes or more)");
        }
        let socket = PathBuf::from(std::ffi::OsString::from_vec(socket.to_vec()));
        if !socket.is_absolute() {
            bail!("its socket, {}, isn't an absolute path", socket.display());
        }
        let count = number(count, "count")?;
        let Some((argv, after)) = usize::try_from(count)
            .ok()
            .filter(|n| *n <= rest.len())
            .map(|n| rest.split_at(n))
        else {
            bail!("{} arguments, not the {count} its count says", rest.len());
        };
        if argv.is_empty() {
            bail!("no program");
        }
        let start = Self {
            token,
            socket,
            cwd: (!cwd.is_empty()).then(|| std::ffi::OsString::from_vec(cwd.to_vec()).into()),
            rows: u16::try_from(number(rows, "rows")?).context("rows")?,
            cols: u16::try_from(number(cols, "columns")?).context("columns")?,
            hold: if hold.is_empty() {
                None
            } else {
                Some(Duration::from_millis(number(hold, "hold")?))
            },
            exit_linger: if exit_linger.is_empty() {
                None
            } else {
                Some(Duration::from_millis(number(exit_linger, "exit linger")?))
            },
            argv: argv
                .iter()
                .map(|a| String::from_utf8(a.to_vec()).context("an argument isn't UTF-8"))
                .collect::<anyhow::Result<_>>()?,
        };
        Ok((start, after.to_vec()))
    }
}

/// The token its starter hands the jar on stdin, never in argv or the
/// environment, which other processes can read, and the program with it. A
/// jar without them refuses to run: every client but a lookup would be
/// refused.
fn read_start(with_env: bool) -> anyhow::Result<(Start, Environment, Info)> {
    use std::io::Read;
    // SPYC-TRAP(jar-token-stdin): never from argv or the environment, which
    // other processes, the jar's own program among them, can read.
    let mut buf = Vec::new();
    std::io::stdin()
        .take(START_MAX + 1)
        .read_to_end(&mut buf)
        .context("spyc-jar: reading its start from stdin")?;
    if buf.len() as u64 > START_MAX {
        bail!("spyc-jar: more than {START_MAX} bytes on stdin; refusing to run");
    }
    Start::parse_with_info(&buf, with_env).context("spyc-jar: no start on stdin; refusing to run")
}

/// The flag that says a start carries its program's environment after its
/// arguments (#2182).
const ENV_FLAG: &str = "--env";

/// A program's environment as a start carries it: each key and its value.
pub type Environment = Vec<(OsString, OsString)>;

/// What a jar holds as a start carries it: each key and its value.
pub type Info = Vec<(String, String)>;

/// The pairs [`Start::env_bytes`] wrote, from the fields after a start's
/// arguments: a count, then that many `KEY=VALUE`; and the fields after
/// them.
fn environment<'a>(fields: &'a [&'a [u8]]) -> anyhow::Result<(Environment, &'a [&'a [u8]])> {
    use std::os::unix::ffi::OsStrExt;
    let [count, rest @ ..] = fields else {
        bail!("no environment after its arguments");
    };
    let count = std::str::from_utf8(count)
        .ok()
        .and_then(|c| c.parse::<usize>().ok())
        .context("its environment's count isn't a number")?;
    let Some((pairs, after)) = (count <= rest.len()).then(|| rest.split_at(count)) else {
        bail!(
            "{} environment pairs, not the {count} its count says",
            rest.len()
        );
    };
    let env = pairs
        .iter()
        .map(|pair| {
            let Some(eq) = pair.iter().position(|&b| b == b'=').filter(|&at| at > 0) else {
                bail!("an environment pair isn't KEY=VALUE");
            };
            Ok((
                OsStr::from_bytes(&pair[..eq]).to_owned(),
                OsStr::from_bytes(&pair[eq + 1..]).to_owned(),
            ))
        })
        .collect::<anyhow::Result<_>>()?;
    Ok((env, after))
}

/// The pairs [`Start::info_bytes`] wrote, from the fields that hold them: a
/// count, then that many keys and values, each text. `None` when there are
/// none there, or they don't read; later fields are read past.
fn info(fields: &[&[u8]]) -> Option<Info> {
    let [count, rest @ ..] = fields else {
        return None;
    };
    let count: usize = std::str::from_utf8(count).ok()?.parse().ok()?;
    rest.get(..count.checked_mul(2)?)?
        .as_chunks::<2>()
        .0
        .iter()
        .map(|[k, v]| {
            let text = |b: &[u8]| String::from_utf8(b.to_vec()).ok();
            Some((text(k)?, text(v)?))
        })
        .collect()
}

/// How long a jar keeps its program's output and exit, once the program has
/// ended, for an owner that isn't there.
const EXIT_LINGER: Duration = Duration::from_secs(60);
/// How long a command-line client waits to reach its jar.
const COMMAND_WAIT: Duration = Duration::from_secs(5);
/// How long `spyc-jar upgrade` waits for the jar's answer: past the longest
/// the jar takes to give one.
const UPGRADE_ANSWER_WAIT: Duration =
    crate::limits::UPGRADE_AT_MOST.saturating_add(Duration::from_secs(10));
const _: () = assert!(UPGRADE_ANSWER_WAIT.as_millis() > crate::limits::UPGRADE_AT_MOST.as_millis());
/// How often `program-events` wakes with nothing heard.
#[cfg(debug_assertions)]
const PROGRAM_EVENTS_TICK: Duration = Duration::from_secs(60);

/// `spyc-jar upgrade SOCKET TOKEN_FILE BINARY`: ask the jar at `SOCKET` to
/// replace its binary with `BINARY`, and report how long its program went
/// unserved.
fn upgrade(socket: &std::path::Path, token: &[u8], binary: String) -> anyhow::Result<()> {
    use crate::client::Client;
    use crate::proto::{Msg, Role};
    let (mut c, _) = Client::connect(socket, Role::Reader, COMMAND_WAIT, token)?;
    let t0 = std::time::Instant::now();
    let until = t0 + UPGRADE_ANSWER_WAIT;
    c.send(&Msg::Upgrade { binary })?;
    loop {
        let left = until
            .saturating_duration_since(std::time::Instant::now())
            .max(crate::limits::SHORTEST_WAIT);
        match c.recv(left)? {
            Some(Msg::Upgraded { build }) => {
                println!(
                    "upgraded in {:.1} ms to {}",
                    t0.elapsed().as_secs_f64() * 1000.0,
                    crate::clean::shown(&build, crate::client::SHOWN_AT_MOST)
                );
                return Ok(());
            }
            Some(Msg::Refused { why, .. }) => bail!(
                "{}",
                crate::clean::shown(&why, crate::client::SHOWN_AT_MOST)
            ),
            Some(_) => {}
            None => bail!("no answer within {UPGRADE_ANSWER_WAIT:?}"),
        }
    }
}

/// `spyc-jar program-events`, a stand-in program for tests: it connects to
/// its jar as role `program`, prints each event it hears as a line, and asks
/// the jar to detach its owner when a line `detach` arrives on its input. A
/// release build has no such subcommand, and exits [`WIRE_NOT_SERVED`] as for
/// any other it doesn't know (#2094).
#[cfg(debug_assertions)]
fn program_events() -> anyhow::Result<()> {
    use crate::client::Client;
    use crate::proto::{Msg, Role};
    let socket = std::env::var_os("SPYC_JAR_SOCKET").context("no SPYC_JAR_SOCKET")?;
    let (client, _) = Client::connect(
        std::path::Path::new(&socket),
        Role::Program,
        COMMAND_WAIT,
        b"",
    )?;
    println!("program: connected");
    let (mut rx, tx) = client.split();
    crate::threads::start("program-input", move || {
        for line in std::io::stdin().lines() {
            if line.is_ok_and(|l| l.trim() == "detach") {
                println!("program: bye");
                let _ = tx.send(&Msg::Detach);
            }
        }
    })
    .context("a thread for the program's input")?;
    loop {
        match rx.recv(PROGRAM_EVENTS_TICK) {
            Ok(Some(Msg::Attached)) => println!("program: attached"),
            Ok(Some(Msg::Detached)) => println!("program: detached"),
            Ok(_) => {}
            Err(_) => return Ok(()),
        }
    }
}

/// A random instance id, from the kernel's randomness by way of std's hasher
/// seed: nothing secret rides on it, it only tells two jars apart.
fn instance() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u32(std::process::id());
    h.finish()
}

/// An instance as the jar writes it, in its description, its `ready` line
/// and its proof line: 16 lowercase hex digits, frozen in v1.
pub(crate) fn instance_word(instance: u64) -> String {
    format!("{instance:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_instance_is_written_as_16_lowercase_hex_digits() {
        assert_eq!(instance_word(0x10f2), "00000000000010f2");
    }

    fn start(argv: &[&str]) -> Start {
        Start {
            token: b"0123456789abcdef0123".to_vec(),
            socket: "/run/j.sock".into(),
            cwd: None,
            rows: 24,
            cols: 80,
            hold: None,
            exit_linger: None,
            argv: argv.iter().map(|a| (*a).to_string()).collect(),
        }
    }

    /// What a starter writes is what the jar reads: every field, spaces and
    /// all, with and without a directory and a hold.
    #[test]
    fn a_start_reads_back_what_its_starter_wrote() {
        let plain = start(&["/bin/sh", "-c", "printf '%s' \"a b\"; exec cat"]);
        let full = Start {
            cwd: Some("/a dir/x".into()),
            rows: 61,
            cols: 397,
            hold: Some(Duration::from_secs(30)),
            exit_linger: Some(UNTIL_READ),
            ..plain.clone()
        };
        for sent in [plain, full] {
            assert_eq!(Start::parse(&sent.encode()).unwrap(), sent);
        }
    }

    /// #1720: a start carries the socket's path and the program's directory
    /// as bytes, so one that isn't UTF-8 reaches the jar as it was written.
    #[test]
    fn a_start_carries_paths_that_arent_utf8() {
        use std::os::unix::ffi::OsStrExt;
        let path = |b: &[u8]| PathBuf::from(std::ffi::OsStr::from_bytes(b));
        let sent = Start {
            socket: path(b"/tmp/caf\xe9/j.sock"),
            cwd: Some(path(b"/home/u/caf\xe9")),
            ..start(&["/bin/cat"])
        };
        assert_eq!(Start::parse(&sent.encode()).unwrap(), sent);
    }

    /// Version 1's start grows at its end, as payloads do (#1798): fields
    /// after the last argument, each ended by a NUL, are a later build's and
    /// read past, so the start reads as version 1 lays it out. Bytes after it
    /// with no closing NUL are still refused, and so is a flag version 1
    /// doesn't name.
    #[test]
    fn a_start_grown_at_its_end_reads_as_version_1s() {
        let sent = start(&["/bin/sh", "-c", "exit 3"]);
        for later in [
            &b"\0"[..],
            b"later\0",
            b"later\0\0another field\0",
            b"not utf-8 \xff\0",
        ] {
            let grown = [&sent.encode()[..], later].concat();
            match Start::parse(&grown) {
                Ok(read) => assert_eq!(read, sent, "grown by {later:?}"),
                Err(e) => panic!("grown by {later:?}, refused: {e:#}"),
            }
        }
        for unended in [&b"later"[..], b"later\0more"] {
            let grown = [&sent.encode()[..], unended].concat();
            assert!(Start::parse(&grown).is_err(), "grown by {unended:?}");
        }
        let no_program = [&start(&[]).encode()[..], b"later\0"].concat();
        assert!(
            Start::parse(&no_program).is_err(),
            "a start with no program"
        );
        let flags = ["--wire", "1", "--later-flag", "1"].map(String::from);
        assert!(
            parse(flags.into_iter()).is_err(),
            "a flag version 1 doesn't name"
        );
    }

    /// #2182: a start with `--env` carries its program's environment after
    /// its arguments, bytes as written, `=` in a value and all; fields after
    /// the pairs are a later build's and read past; and a jar without
    /// `--env` reads past the pairs, as a version-1 jar does.
    #[test]
    fn a_start_carries_an_environment_after_its_arguments() {
        use std::os::unix::ffi::OsStrExt;
        let sent = start(&["/bin/sh", "-c", "env"]);
        let env: Environment = vec![
            ("SPYC_PANE_ID".into(), "p-1".into()),
            ("A".into(), "b=c d".into()),
            ("EMPTY".into(), OsString::new()),
            ("RAW".into(), OsStr::from_bytes(b"caf\xe9").to_owned()),
        ];
        let bytes = [&sent.encode()[..], &Start::env_bytes(&env)].concat();
        assert_eq!(
            Start::parse_with_env(&bytes).unwrap(),
            (sent.clone(), env.clone())
        );
        assert_eq!(
            Start::parse(&bytes).unwrap(),
            sent,
            "read past without --env"
        );
        let later = [&bytes[..], b"later\0"].concat();
        assert_eq!(Start::parse_with_env(&later).unwrap(), (sent.clone(), env));
        let none = [&sent.encode()[..], &Start::env_bytes(&[])].concat();
        assert_eq!(Start::parse_with_env(&none).unwrap(), (sent, Vec::new()));
    }

    /// #2230: a start says what its jar holds after its arguments, or after
    /// the environment with `--env`, values as written; a jar of version 1
    /// that reads no such pairs reads past them; a start with none, or with
    /// pairs that don't read, holds nothing told; and fields after the pairs
    /// are a later build's.
    #[test]
    fn a_start_says_what_its_jar_holds_after_its_arguments() {
        let sent = start(&["/bin/sh", "-c", "exec cat"]);
        let told: Info = vec![
            ("is".into(), "capture".into()),
            ("command".into(), "echo $$; exec cat".into()),
            ("label".into(), String::new()),
        ];
        let pairs = Start::info_bytes(&told);
        let bare = [&sent.encode()[..], &pairs].concat();
        assert_eq!(
            Start::parse_with_info(&bare, false).unwrap(),
            (sent.clone(), Vec::new(), told.clone())
        );
        assert_eq!(Start::parse(&bare).unwrap(), sent, "read past");
        let env: Environment = vec![("A".into(), "b".into())];
        let with_env = [&sent.encode()[..], &Start::env_bytes(&env), &pairs].concat();
        assert_eq!(
            Start::parse_with_info(&with_env, true).unwrap(),
            (sent.clone(), env.clone(), told.clone())
        );
        assert_eq!(
            Start::parse_with_env(&with_env).unwrap(),
            (sent.clone(), env),
            "read past"
        );
        let later = [&bare[..], b"later\0"].concat();
        assert_eq!(Start::parse_with_info(&later, false).unwrap().2, told);
        for unread in [&b""[..], b"x\0", b"2\0is\0capture\0", b"1\0is\0\xff\0"] {
            let grown = [&sent.encode()[..], unread].concat();
            assert_eq!(
                Start::parse_with_info(&grown, false).unwrap(),
                (sent.clone(), Vec::new(), Vec::new()),
                "{unread:?}"
            );
        }
    }

    /// An environment a start says it carries and doesn't, cut short, or
    /// with a pair that isn't `KEY=VALUE`, starts nothing.
    #[test]
    fn a_start_without_the_environment_it_says_it_carries_is_refused() {
        let head = start(&["/bin/cat"]).encode();
        let with = |tail: &[u8]| Start::parse_with_env(&[&head[..], tail].concat());
        let whole = Start::env_bytes(&[("K".into(), "v".into()), ("L".into(), "w".into())]);
        assert!(with(&whole).is_ok(), "premise: the whole environment reads");
        for cut in 0..whole.len() {
            assert!(with(&whole[..cut]).is_err(), "{:?}", &whole[..cut]);
        }
        for bad in [&b"1\0NOEQUALS\0"[..], b"1\0=v\0", b"x\0K=v\0", b"2\0K=v\0"] {
            assert!(with(bad).is_err(), "{bad:?}");
        }
    }

    /// What a detached start says of a jar that didn't start is its error
    /// and its causes on one line, without a backtrace.
    #[test]
    fn a_failed_start_says_its_error_and_causes_on_one_line() {
        let said = "Error: spyc-jar: no start on stdin; refusing to run\n\nCaused by:\n    0: its socket isn't absolute\n    1: why\n\nStack backtrace:\n   0: x\n";
        assert_eq!(
            why_it_failed(said),
            "spyc-jar: no start on stdin; refusing to run: its socket isn't absolute: why"
        );
        assert_eq!(why_it_failed(""), "it said nothing");
    }

    /// A start cut short, run on, or missing its token or program, starts
    /// nothing: never a program short of its last argument.
    #[test]
    fn a_short_or_partial_start_is_refused() {
        let whole = start(&["/bin/sh", "-c", "exit 3"]).encode();
        for cut in 0..whole.len() {
            assert!(Start::parse(&whole[..cut]).is_err(), "{:?}", &whole[..cut]);
        }
        assert!(
            Start::parse(&[&whole[..], b"x"].concat()).is_err(),
            "bytes after the start"
        );
        let refused = [
            Start {
                token: b"short".to_vec(),
                ..start(&["/bin/cat"])
            },
            start(&[]),
            Start {
                socket: "j.sock".into(),
                ..start(&["/bin/cat"])
            },
        ];
        for bad in refused {
            assert!(Start::parse(&bad.encode()).is_err(), "{bad:?}");
        }
        let mut not_utf8 = start(&["/bin/cat", "x"]).encode();
        let x = not_utf8.len() - 2;
        not_utf8[x] = 0xff;
        assert!(Start::parse(&not_utf8).is_err(), "an argument not UTF-8");
        let huge = b"0123456789abcdef0123\0/j.sock\0\x0070000\x0080\0\0\x001\0/bin/cat\0";
        assert!(Start::parse(&huge[..]).is_err(), "rows past a u16");
        let fine = b"0123456789abcdef0123\0/j.sock\0\x0060000\x0080\0\0\x001\0/bin/cat\0";
        assert!(
            Start::parse(&fine[..]).is_ok(),
            "premise: only the rows are wrong"
        );
    }

    /// A private directory under `/tmp` for a test's socket (a socket's
    /// path is short), removed when it is dropped.
    struct SocketDir(PathBuf);

    impl SocketDir {
        fn new(name: &str) -> Self {
            let dir = PathBuf::from(format!("/tmp/jar-clear-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&dir)
                .expect("a directory");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for SocketDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A dead socket at the jar's path, which refuses a connection, is removed
    /// (#1742).
    #[test]
    fn a_dead_socket_is_removed() {
        let dir = SocketDir::new("dead");
        let socket = dir.path().join("j.sock");
        crate::dead_socket::dead_socket(&socket);
        clear_dead_socket(&socket).expect("a dead socket is no one's");
        assert!(socket.symlink_metadata().is_err(), "the dead socket stayed");
        clear_dead_socket(&socket).expect("nothing there is no one's");
    }

    /// A socket something listens at is left, and the jar refuses to run.
    #[test]
    fn a_live_socket_is_left_and_refused() {
        let dir = SocketDir::new("live");
        let socket = dir.path().join("j.sock");
        let _live = UnixListener::bind(&socket).unwrap();
        let e = clear_dead_socket(&socket).expect_err("a live socket is someone's");
        assert!(format!("{e:#}").contains("already listening"), "{e:#}");
        assert!(
            socket.symlink_metadata().is_ok(),
            "a live socket was removed"
        );
    }

    /// A connection turned away otherwise than refused (`EACCES` here: the
    /// socket's mode lets no one connect) says nothing about a jar there:
    /// the socket is left, and the refusal names it.
    #[test]
    fn a_socket_that_turns_a_connection_away_otherwise_is_left_and_named() {
        let dir = SocketDir::new("eacces");
        let socket = dir.path().join("j.sock");
        let _live = UnixListener::bind(&socket).unwrap();
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o000)).unwrap();
        let e = clear_dead_socket(&socket).expect_err("a socket that can't be told about");
        let said = format!("{e:#}");
        assert!(
            said.contains("can't tell") && said.contains(&socket.display().to_string()),
            "{said}"
        );
        assert!(socket.symlink_metadata().is_ok(), "the socket was removed");
    }

    /// A link at the jar's path, to a dead socket, is removed neither itself
    /// nor through: only a socket is.
    #[test]
    fn a_link_at_the_path_is_left_and_so_is_what_it_leads_to() {
        let dir = SocketDir::new("link");
        let socket = dir.path().join("j.sock");
        let dead = dir.path().join("dead.sock");
        crate::dead_socket::dead_socket(&dead);
        std::os::unix::fs::symlink(&dead, &socket).unwrap();
        let e = clear_dead_socket(&socket).expect_err("a link is no socket");
        assert!(format!("{e:#}").contains("no socket"), "{e:#}");
        assert!(
            socket
                .symlink_metadata()
                .is_ok_and(|m| m.file_type().is_symlink()),
            "the link was removed"
        );
        assert!(
            dead.symlink_metadata().is_ok(),
            "the socket it leads to was removed"
        );
    }
}
