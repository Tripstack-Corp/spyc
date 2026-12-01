//! The program's PTY, opened and spawned with nothing `unsafe`.
//!
//! rustix opens the pair, and the program starts through `spyc-jar
//! pty-child`, which leaves
//! the jar's session, takes the PTY as its controlling terminal and `exec`s
//! the program, all as safe calls. The master stays a plain descriptor, so it
//! can cross an upgrade's `exec` (R33).

use std::fs::File;
use std::os::fd::OwnedFd;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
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
    cmd.arg("pty-child").arg("--").args(&cfg.argv);
    cmd.stdin(slave.try_clone()?)
        .stdout(slave.try_clone()?)
        .stderr(slave);
    if let Some(cwd) = &cfg.cwd {
        cmd.current_dir(cwd);
    }
    // Where the program, and anything it starts, finds this jar: the program
    // connects as role `program` to hear of attaches, and an agent's MCP proxy
    // asks the jar where its owner is, without working out the path again
    // from an environment that may have changed.
    cmd.env("SPYC_JAR_SOCKET", &cfg.socket);
    let child = cmd.spawn().context("spawn the program")?;
    Ok(child.id())
}

/// Give the program `SIGTTOU` at its default, as a plain child of a shell
/// has it (review finding B6): spyc ignores it, and an ignored signal stays
/// ignored across `exec`, so a jarred shell's `stty tostop` did nothing.
/// A signal with a handler is reset to its default by `exec`, and
/// signal-hook sets one without `unsafe`.
// SPYC-TRAP(jar-program-ttou-default): the program's SIGTTOU is a plain
// child's; the jar's starter, spyc, ignores it.
fn default_ttou() {
    let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let _ = signal_hook::flag::register(signal_hook::consts::SIGTTOU, flag);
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
    std::env::var("SPYC_JAR_START_NOTICE_MS")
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
    let why = if cfg!(target_os = "macos") {
        " macOS may still be checking spyc's binary before its first run."
    } else {
        ""
    };
    format!(
        "\r\n[spyc] This program hasn't started after {secs} s: spyc's helper, which \
         starts it ({helper} …), hasn't run yet.{why} spyc keeps waiting for it.\r\n"
    )
}

/// `spyc-jar pty-child -- PROGRAM [ARGS…]`, with the PTY's slave on standard
/// input, output and error: a new session, the PTY as its controlling
/// terminal, then the program in this process's place.
pub fn child(argv: &[String]) -> anyhow::Result<()> {
    let program = argv.first().context("pty-child: no program")?;
    // Started, and not yet the leader of a group of its own.
    crate::pause::at("program-start");
    rustix::process::setsid().context("pty-child: setsid")?;
    rustix::process::ioctl_tiocsctty(std::io::stdin()).context("pty-child: TIOCSCTTY")?;
    default_ttou();
    let err = Command::new(program).args(&argv[1..]).exec();
    Err(anyhow::anyhow!("{program}: {err}"))
}
