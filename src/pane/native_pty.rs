//! A pane's PTY of spyc's own (#1334). Its master and slave are close-on-exec
//! from the call that opens each, so a child that another thread starts while
//! a pane opens can't get either, and keep the program's terminal open after
//! the program ends. portable-pty's `openpty` marks them close-on-exec only
//! after opening them, and spawns only on a slave it opened itself, so spyc
//! opens the PTY and starts the program here. portable-pty's `MasterPty` and
//! `Child` stay the interface the rest of the pane uses.
//!
//! The start does what portable-pty's did: the program leads a session of its
//! own with the PTY as its controlling terminal, and starts with default
//! signal handlers, an empty signal mask and no descriptor of spyc's past its
//! standard streams. `SHELL` and `HOME`, when spyc's environment lacks them,
//! come from the password database through `getpwuid_r` (#1325).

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
    let mut cmd = std::process::Command::new(resolved);
    cmd.arg0(program).args(&argv[1..]).current_dir(&dir);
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
    // SAFETY: `child_side` runs in the child between fork and exec, so it
    // makes only async-signal-safe calls (`signal`, `sigprocmask`, `setsid`,
    // `ioctl`, `getrlimit`, `fcntl`): none allocates or takes a lock another
    // thread of spyc's may have held at the fork.
    unsafe { cmd.pre_exec(child_side) };
    cmd.spawn().with_context(|| format!("start {program}"))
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

/// The program's side of the start, between fork and exec: default handlers
/// for the signals spyc handles, an empty mask, a session of its own with the
/// PTY (its standard input by now) as its controlling terminal, and every
/// other descriptor closed at the exec. Async-signal-safe calls only.
fn child_side() -> io::Result<()> {
    for signal in [
        libc::SIGCHLD,
        libc::SIGHUP,
        libc::SIGINT,
        libc::SIGQUIT,
        libc::SIGTERM,
        libc::SIGALRM,
    ] {
        // SAFETY: setting a signal's default action touches no memory of
        // this process's.
        unsafe { libc::signal(signal, libc::SIG_DFL) };
    }
    // SAFETY: an empty set, zeroed then emptied, is a valid `sigset_t`.
    unsafe {
        let mut empty: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&raw mut empty);
        libc::sigprocmask(libc::SIG_SETMASK, &raw const empty, std::ptr::null_mut());
    }
    rustix::process::setsid()?;
    // std has put the slave on descriptor 0 before this runs.
    rustix::process::ioctl_tiocsctty(rustix::stdio::stdin())?;
    let limit = rustix::process::getrlimit(rustix::process::Resource::Nofile)
        .current
        .unwrap_or(u64::MAX)
        .min(1 << 16);
    let limit = libc::c_int::try_from(limit).unwrap_or(libc::c_int::MAX);
    for fd in 3..limit {
        // SAFETY: `fcntl` on a descriptor that isn't open fails with
        // `EBADF` and changes nothing.
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The program leads a session of its own with the PTY as its controlling
    /// terminal, as portable-pty's start made it: only such a process can
    /// open `/dev/tty`, and its group is the terminal's foreground group.
    #[test]
    fn a_program_started_here_has_the_pty_as_its_terminal() {
        let (master, slave) = open(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .unwrap();
        let argv = [
            "/bin/sh".to_string(),
            "-c".to_string(),
            "exec 3</dev/tty && echo has-a-terminal".to_string(),
        ];
        let mut child = spawn(&slave, Path::new("/"), &argv, &[]).unwrap();
        drop(slave);
        let mut reader = master.try_clone_reader().unwrap();
        let mut said = Vec::new();
        reader.read_to_end(&mut said).unwrap();
        let status = child.wait().unwrap();
        let said = String::from_utf8_lossy(&said);
        assert!(
            status.success() && said.contains("has-a-terminal"),
            "{status}: {said:?}"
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
