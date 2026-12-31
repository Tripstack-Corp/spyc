//! The program's PTY, opened and spawned with nothing `unsafe`.
//!
//! rustix opens the pair, and the program starts through `spyc-jar
//! pty-child`, which leaves
//! the jar's session, takes the PTY as its controlling terminal and `exec`s
//! the program, all as safe calls. The master stays a plain descriptor, so it
//! can cross an upgrade's `exec`.

use std::fs::File;
use std::os::fd::OwnedFd;
use std::os::unix::fs::OpenOptionsExt;
use std::process::Command;

use anyhow::Context;
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};

use crate::state::Config;

/// Open a PTY at the configured size and start the program on it: the
/// master, and the program's pid.
pub(crate) fn spawn(cfg: &Config) -> anyhow::Result<(OwnedFd, u32)> {
    let (master, slave) = open(cfg)?;
    Ok((master, start(cfg, slave)?))
}

/// Open a PTY at the configured size: its master, and its slave for the
/// program [`start`] runs on it.
pub(crate) fn open(cfg: &Config) -> anyhow::Result<(OwnedFd, File)> {
    let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).context("open a PTY")?;
    rustix::io::fcntl_setfd(&master, rustix::io::FdFlags::CLOEXEC)?;
    grantpt(&master).context("grantpt")?;
    unlockpt(&master).context("unlockpt")?;
    let name = ptsname(&master, Vec::new()).context("ptsname")?;
    let name = name.to_str().context("the PTY's name isn't UTF-8")?;
    // Not as the jar's controlling terminal: the jar leads its own session.
    let slave = File::options()
        .read(true)
        .write(true)
        .custom_flags(i32::try_from(rustix::fs::OFlags::NOCTTY.bits()).context("O_NOCTTY")?)
        .open(name)
        .with_context(|| format!("open {name}"))?;
    rustix::termios::tcsetwinsize(
        &master,
        rustix::termios::Winsize {
            ws_row: cfg.rows,
            ws_col: cfg.cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        },
    )
    .context("size the PTY")?;
    Ok((master, slave))
}

/// Start the program on the PTY whose slave is `slave`: its pid.
pub(crate) fn start(cfg: &Config, slave: File) -> anyhow::Result<u32> {
    let mut cmd = Command::new(std::env::current_exe().context("the jar's own binary")?);
    cmd.arg("pty-child");
    // The jar has a umask of its own by now; the program gets its starter's.
    if let Some(umask) = crate::clean_slate::starters_umask() {
        cmd.arg(UMASK_FLAG).arg(format!("{:o}", umask.bits()));
    }
    // Its core limit too.
    if let Some(core) = crate::clean_slate::starters_core() {
        let soft = (core.current).map_or_else(|| UNLIMITED.to_string(), |b| b.to_string());
        cmd.arg(CORE_FLAG).arg(soft);
    }
    cmd.arg("--").args(&cfg.argv);
    cmd.stdin(slave.try_clone()?)
        .stdout(slave.try_clone()?)
        .stderr(slave);
    if let Some(cwd) = &cfg.cwd {
        cmd.current_dir(cwd);
    }
    // What the start carried for the program (`--env`), before the jar's own
    // socket, which a start can't name otherwise.
    cmd.envs(cfg.env.iter().map(|(k, v)| (k, v)));
    // Where the program, and anything it starts, finds this jar: the program
    // connects as role `program` to hear of attaches, and an agent's MCP proxy
    // asks the jar where its owner is, without working out the path again
    // from an environment that may have changed.
    cmd.env("SPYC_JAR_SOCKET", &cfg.socket);
    let child = cmd.spawn().context("spawn the program")?;
    Ok(child.id())
}

/// Run `program` in this process's place with every signal at its default
/// and none blocked (#1696): what it returns is why it couldn't. An ignored
/// signal stays ignored across `exec`, as does the signal mask, and the jar's
/// starter passes on both: spyc ignores `SIGTTOU`, so a jarred shell's
/// `stty tostop` would do nothing, and a `nohup` spyc ignores `SIGHUP`, so
/// closing a tab couldn't hang its program up. macOS's `posix_spawn` sets both
/// in an `exec` of its own (`POSIX_SPAWN_SETEXEC`), and runs a file `exec`
/// refuses (`ENOEXEC`, a script with no `#!` line) through `/bin/sh`, as the
/// `execvp` before it did.
// SPYC-TRAP(jar-program-ttou-default): the program's signals are a plain
// child's, every one at its default and the mask empty; the jar's starter,
// spyc, ignores SIGTTOU, and may ignore SIGHUP or block signals. Linux can't
// reset what signal-hook refuses (SIGILL, SIGFPE, SIGSEGV) or the C
// library's own signals (32 and 33 under glibc, 32 to 34 under musl);
// SIGKILL and SIGSTOP can't be ignored. Without a jar, spyc's own PTY start
// resets SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGCHLD and SIGALRM and empties the mask,
// so a jarless program inherits spyc's ignored SIGTTOU, and any other signal
// spyc inherited ignored.
#[cfg(target_os = "macos")]
fn exec_at_defaults(program: &str, args: &[String]) -> std::io::Error {
    let args = args.iter().map(String::as_str);
    let words: Vec<&str> = std::iter::once(program).chain(args.clone()).collect();
    let tried = match spawn_exec(program, &words) {
        Err(nix::errno::Errno::ENOEXEC) if program.contains('/') => {
            let words: Vec<&str> = ["sh", program].into_iter().chain(args).collect();
            spawn_exec("/bin/sh", &words)
        }
        tried => tried,
    };
    match tried {
        Err(errno) => errno.into(),
        Ok(_) => std::io::Error::other("posix_spawn started a child, not an exec"),
    }
}

/// `posix_spawn` `program` with `words` as its arguments, in this process's
/// place, every signal at its default and the mask empty; `posix_spawnp` for
/// a name with no `/`, which looks along `PATH`.
#[cfg(target_os = "macos")]
fn spawn_exec(program: &str, words: &[&str]) -> nix::Result<nix::unistd::Pid> {
    use nix::spawn::{PosixSpawnAttr, PosixSpawnFileActions, PosixSpawnFlags};
    use nix::sys::signal::{SigSet, Signal};
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let c_string = |s: &[u8]| CString::new(s).map_err(|_| nix::errno::Errno::EINVAL);
    let mut defaults = SigSet::all();
    defaults.remove(Signal::SIGKILL);
    defaults.remove(Signal::SIGSTOP);
    let mut attr = PosixSpawnAttr::init()?;
    attr.set_sigdefault(&defaults)?;
    attr.set_sigmask(&SigSet::empty())?;
    attr.set_flags(
        PosixSpawnFlags::POSIX_SPAWN_SETSIGDEF
            | PosixSpawnFlags::POSIX_SPAWN_SETSIGMASK
            | PosixSpawnFlags::from_bits_retain(nix::libc::POSIX_SPAWN_SETEXEC),
    )?;
    let path = c_string(program.as_bytes())?;
    let argv = words
        .iter()
        .map(|w| c_string(w.as_bytes()))
        .collect::<nix::Result<Vec<_>>>()?;
    let envp = std::env::vars_os()
        .filter(|(k, _)| crate::program_env::passed_on(k))
        .map(|(k, v)| c_string(&[k.as_bytes(), b"=", v.as_bytes()].concat()))
        .collect::<nix::Result<Vec<_>>>()?;
    let actions = PosixSpawnFileActions::init()?;
    if program.contains('/') {
        nix::spawn::posix_spawn(path.as_c_str(), &actions, &attr, &argv, &envp)
    } else {
        nix::spawn::posix_spawnp(&path, &actions, &attr, &argv, &envp)
    }
}

/// [`exec_at_defaults`] elsewhere: a signal with a handler is reset to its
/// default by `exec`, so each one ignored gets a handler, which signal-hook
/// sets without `unsafe`; then the mask is emptied, which std's `exec`
/// leaves as it was. signal-hook refuses `SIGILL`, `SIGFPE` and `SIGSEGV`,
/// which Linux delivers at their defaults to a fault however they are set,
/// and the C library refuses its own (32 and 33 under glibc, 32 to 34 under
/// musl), so those stay as the jar's starter left them.
#[cfg(not(target_os = "macos"))]
fn exec_at_defaults(program: &str, args: &[String]) -> std::io::Error {
    use std::os::unix::process::CommandExt;
    for signal in ignored() {
        if !signal_hook::consts::FORBIDDEN.contains(&signal) {
            let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let _ = signal_hook::flag::register(signal, flag);
        }
    }
    #[cfg(target_os = "linux")]
    {
        use nix::sys::signal::{SigSet, SigmaskHow, pthread_sigmask};
        if let Err(errno) = pthread_sigmask(SigmaskHow::SIG_SETMASK, Some(&SigSet::empty()), None) {
            return errno.into();
        }
    }
    // Nothing ignored and nothing blocked, and no code of the program's own
    // run yet: what a test reads as what the program starts with (#2023).
    crate::pause::at("program-exec");
    let mut cmd = Command::new(program);
    cmd.args(args);
    crate::program_env::scrub(&mut cmd);
    cmd.exec()
}

#[cfg(not(target_os = "macos"))]
fn ignored() -> Vec<i32> {
    let mask = std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| {
            status
                .lines()
                .find_map(|l| l.strip_prefix("SigIgn:"))
                .and_then(|hex| u64::from_str_radix(hex.trim(), 16).ok())
        })
        .unwrap_or(u64::MAX);
    (1..=64).filter(|n| mask & (1 << (n - 1)) != 0).collect()
}

/// How long a program's start may take before its tab is told it hasn't
/// started: a bound on the wait only, as spyc's own for a program it starts
/// without a jar. What the tab is then told is what [`watch_start`] finds.
const START_NOTICE_AFTER: std::time::Duration = std::time::Duration::from_secs(10);

/// [`START_NOTICE_AFTER`], or in a debug build `SPYC_JAR_START_NOTICE_MS`,
/// for a test that holds a program's start. A release build reads no
/// environment for it.
#[cfg(debug_assertions)]
pub(crate) fn start_notice_after() -> std::time::Duration {
    crate::knobs::var("SPYC_JAR_START_NOTICE_MS")
        .ok()
        .and_then(|ms| ms.parse().ok())
        .map_or(START_NOTICE_AFTER, std::time::Duration::from_millis)
}

#[cfg(not(debug_assertions))]
pub(crate) const fn start_notice_after() -> std::time::Duration {
    START_NOTICE_AFTER
}

/// What a tab is told of a program that hasn't started after `secs`.
///
/// Its helper is named `helper`. spyc says the same of a program it starts
/// itself, so a tab says it with a jar or without. Only macOS checks a new
/// executable before its first run, so only there does the line say so.
#[must_use]
pub fn start_notice(secs: u64, helper: &str) -> String {
    not_started(
        secs,
        &format!("spyc's helper, which starts it ({helper} …), hasn't run yet"),
    )
}

/// [`start_notice`] for a program whose jar doesn't listen yet: it may be
/// waiting for its lock, and has asked no helper to run.
#[must_use]
pub fn jar_notice(secs: u64) -> String {
    not_started(secs, "its jar isn't ready yet")
}

fn not_started(secs: u64, why: &str) -> String {
    let check = if cfg!(target_os = "macos") {
        " macOS may still be checking spyc's binary before its first run."
    } else {
        ""
    };
    format!(
        "\r\n[spyc] This program hasn't started after {secs} s: {why}.{check} spyc keeps \
         waiting for it.\r\n"
    )
}

/// The flag that gives `pty-child` the program's umask, in octal.
const UMASK_FLAG: &str = "--umask";

/// The flag that gives `pty-child` the program's soft core limit, in bytes
/// or [`UNLIMITED`].
const CORE_FLAG: &str = "--core";
const UNLIMITED: &str = "unlimited";

const CHILD_USAGE: &str =
    "usage: spyc-jar pty-child [--umask MASK] [--core BYTES|unlimited] -- PROGRAM [ARGS…]";

/// `spyc-jar pty-child [--umask MASK] [--core BYTES|unlimited] -- PROGRAM
/// [ARGS…]`, its arguments in `words`.
///
/// The PTY's slave is on standard input, output and error: a new session, the
/// PTY as its controlling terminal, the umask, the core limit, then the
/// program in this process's place.
pub fn child(words: &[String]) -> anyhow::Result<()> {
    let (mut umask, mut core, mut rest) = (None, None, words);
    let argv = loop {
        match rest {
            [flag, mask, more @ ..] if flag == UMASK_FLAG => {
                let bits =
                    rustix::fs::RawMode::from_str_radix(mask, 8).context("pty-child: umask")?;
                umask = Some(rustix::fs::Mode::from_bits_truncate(bits));
                rest = more;
            }
            [flag, soft, more @ ..] if flag == CORE_FLAG => {
                core = Some(match soft.as_str() {
                    UNLIMITED => None,
                    bytes => Some(bytes.parse::<u64>().context("pty-child: core limit")?),
                });
                rest = more;
            }
            [dashes, argv @ ..] if dashes == "--" => break argv,
            _ => anyhow::bail!(CHILD_USAGE),
        }
    };
    let program = argv.first().context("pty-child: no program")?;
    // Started, and not yet the leader of a group of its own.
    crate::pause::at("program-start");
    rustix::process::setsid().context("pty-child: setsid")?;
    rustix::process::ioctl_tiocsctty(std::io::stdin()).context("pty-child: TIOCSCTTY")?;
    if let Some(umask) = umask {
        rustix::process::umask(umask);
    }
    if let Some(soft) = core {
        crate::clean_slate::restore_core(soft);
    }
    let err = exec_at_defaults(program, &argv[1..]);
    Err(anyhow::anyhow!("{program}: {err}"))
}
