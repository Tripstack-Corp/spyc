//! A PTY of spyc's own, both ends close-on-exec from their open, and a
//! program started on it (#1844).
//!
//! portable-pty's `openpty` marks the pair close-on-exec only after opening
//! it, so a process another thread starts in between keeps a copy of the
//! program's terminal, and spyc sees the program's output end only when that
//! process ends. rustix opens both ends with `O_CLOEXEC`; macOS's
//! `posix_openpt` passes the flag to its `open("/dev/ptmx")`. portable-pty
//! can't start a program on a pair it didn't open, so [`spawn`] does what its
//! `spawn_command` does: the program leads a session of its own with the PTY
//! as its controlling terminal, six signals back at their defaults, an empty
//! signal mask, and no descriptor above 2.

use std::cell::Cell;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Weak};

use anyhow::Context;
use portable_pty::{MasterPty, PtySize};
use rustix::fs::{Access, Mode, OFlags};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{SpecialCodeIndex, Winsize};

/// The signals portable-pty's `spawn_command` puts back at their defaults.
const DEFAULT_SIGNALS: [i32; 6] = [
    libc::SIGCHLD,
    libc::SIGHUP,
    libc::SIGINT,
    libc::SIGQUIT,
    libc::SIGTERM,
    libc::SIGALRM,
];

/// A PTY's master, as a host holds it.
pub(super) struct NativeMaster {
    fd: Arc<OwnedFd>,
    tty_name: PathBuf,
    took_writer: Cell<bool>,
}

/// Who is in front on a PTY of spyc's own, for a thread that doesn't hold it:
/// it keeps the PTY open no longer than its host does.
pub(in crate::pane) struct Front(Weak<OwnedFd>);

impl Front {
    /// The process group in front, while the PTY is open.
    pub(in crate::pane) fn group(&self) -> Option<u32> {
        let front = rustix::termios::tcgetpgrp(&*self.0.upgrade()?).ok()?;
        u32::try_from(front.as_raw_nonzero().get()).ok()
    }
}

impl super::PtyHost {
    /// Who is in front on its PTY; `None` for one in a jar.
    pub(in crate::pane) fn front(&self) -> Option<Front> {
        let master: &dyn MasterPty = &*self.master;
        let master = master.downcast_ref::<NativeMaster>()?;
        Some(Front(Arc::downgrade(&master.fd)))
    }

    /// Whether a signal may go to the group `pgid`, read as the one in front of a
    /// PTY of spyc's own: one that has gone may be a stranger's by its number
    /// (`spyc_jar::groups`).
    pub(super) fn front_is_there(&self, pgid: u32) -> bool {
        let master: &dyn MasterPty = &*self.master;
        (master.downcast_ref::<NativeMaster>())
            .is_none_or(|master| spyc_jar::groups::Group::still_in_front(&master.fd, pgid))
    }
}

/// Open a PTY of `size`: its master, and its slave for [`spawn`].
pub(super) fn open(size: PtySize) -> anyhow::Result<(NativeMaster, OwnedFd)> {
    // SPYC-TRAP(pty-open-cloexec): both ends are close-on-exec from their open;
    // set after, a process another thread starts between holds the PTY open.
    let cloexec = OpenptFlags::from_bits_retain(OFlags::CLOEXEC.bits());
    let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | cloexec).context("open a PTY")?;
    grantpt(&master).context("grantpt")?;
    unlockpt(&master).context("unlockpt")?;
    let name = ptsname(&master, Vec::new()).context("ptsname")?;
    let slave = rustix::fs::open(
        name.as_c_str(),
        OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .with_context(|| format!("open {}", name.to_string_lossy()))?;
    rustix::termios::tcsetwinsize(&master, winsize(size)).context("size the PTY")?;
    let tty_name = PathBuf::from(OsStr::from_bytes(name.as_bytes()));
    Ok((
        NativeMaster {
            fd: Arc::new(master),
            tty_name,
            took_writer: Cell::new(false),
        },
        slave,
    ))
}

/// A PTY of `(rows, cols)` for a test: its master and its slave.
#[cfg(test)]
pub fn for_a_test((rows, cols): (u16, u16)) -> anyhow::Result<(OwnedFd, OwnedFd)> {
    let (master, slave) = open(PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    })?;
    let fd = Arc::into_inner(master.fd).context("the only handle")?;
    Ok((fd, slave))
}

const fn winsize(size: PtySize) -> Winsize {
    Winsize {
        ws_row: size.rows,
        ws_col: size.cols,
        ws_xpixel: size.pixel_width,
        ws_ypixel: size.pixel_height,
    }
}

/// What a spyc run in another spyc's pane sees of that pane: its spyc, its id
/// and its context. A program here is in no such pane, whatever `env` names.
const OF_AN_OUTER_PANE: [&str; 3] = [
    "SPYC_MCP_SOCK",
    "SPYC_PANE_ID",
    crate::context::CONTEXT_ENV_VAR,
];

/// Whether a program started here, in no jar of its own, is given spyc's own
/// variable `key`. The jar spyc itself is in isn't the jar of a pane `env`
/// names, whose agent would act in the outer spyc's project by it (#2066). A
/// program told of no pane keeps it: `spyc attach` and `spyc shutdown`
/// refuse by it (`jar::attach::inside_spyc_here`).
fn inherited(key: &OsStr, env: &[(String, String)]) -> bool {
    let in_a_pane = env.iter().any(|(k, _)| k == "SPYC_PANE_ID");
    spyc_jar::program_env::passed_on(key)
        && !OF_AN_OUTER_PANE.iter().any(|name| key == *name)
        && !(in_a_pane && key == "SPYC_JAR_SOCKET")
}

/// Start `argv` on the PTY whose slave is `slave`, in `cwd` (home when it
/// isn't a directory), with what of spyc's environment is [`inherited`] and
/// `env` over it.
pub(in crate::pane) fn spawn(
    slave: &OwnedFd,
    argv: &[String],
    cwd: &Path,
    env: &[(String, String)],
) -> anyhow::Result<std::process::Child> {
    let program = argv.first().context("no program to start")?;
    let mut vars: Vec<(OsString, OsString)> = std::env::vars_os()
        .filter(|(k, _)| inherited(k, env))
        .collect();
    vars.extend(env.iter().map(|(k, v)| (k.into(), v.into())));
    if !vars.iter().any(|(k, _)| k == "SHELL") {
        vars.push(("SHELL".into(), users_shell()));
    }
    let dir = if cwd.is_dir() {
        cwd.to_path_buf()
    } else {
        std::env::home_dir().context("no home directory to start in")?
    };
    let path = vars.iter().rev().find(|(k, _)| k == "PATH").map(|(_, v)| v);
    let mut cmd = Command::new(resolve(program.as_ref(), &dir, path)?);
    cmd.arg0(program).args(&argv[1..]);
    cmd.current_dir(&dir).env_clear().envs(vars);
    cmd.stdin(Stdio::from(slave.try_clone()?))
        .stdout(Stdio::from(slave.try_clone()?))
        .stderr(Stdio::from(slave.try_clone()?));
    let open_max = open_max();
    // SAFETY: the closure runs in the forked child before `exec`, where only
    // async-signal-safe calls may run. It calls `signal`, `sigemptyset`,
    // `sigprocmask`, `setsid` and `fcntl`, each on POSIX's list of
    // async-signal-safe functions; `ioctl(TIOCSCTTY)` and, on Linux,
    // `syscall(SYS_close_range)`, each a bare system call; and
    // `io::Error::last_os_error`, which reads `errno` and allocates nothing.
    // It takes no lock and touches only its own copy of `open_max` and a
    // `sigset_t` on its stack, zeroed and then set by `sigemptyset`. fd 0 is
    // the PTY's slave: std puts it there before the closure runs.
    unsafe {
        cmd.pre_exec(move || {
            for signal in DEFAULT_SIGNALS {
                libc::signal(signal, libc::SIG_DFL);
            }
            let mut empty: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&raw mut empty);
            libc::sigprocmask(libc::SIG_SETMASK, &raw const empty, std::ptr::null_mut());
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            // `TIOCSCTTY` is a `u32` on macOS, where `ioctl` takes a `c_ulong`;
            // on Linux it already has the request's type.
            #[cfg(target_os = "macos")]
            let tiocsctty = libc::c_ulong::from(libc::TIOCSCTTY);
            #[cfg(not(target_os = "macos"))]
            let tiocsctty = libc::TIOCSCTTY;
            if libc::ioctl(0, tiocsctty, 0) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            // Marked, not closed: std's own pipe, which tells the parent why
            // `exec` failed, is one of them (#1889). A kernel older than 5.11
            // refuses the flag.
            #[cfg(target_os = "linux")]
            let marked = libc::syscall(
                libc::SYS_close_range,
                3,
                libc::c_uint::MAX,
                libc::CLOSE_RANGE_CLOEXEC,
            ) == 0;
            #[cfg(not(target_os = "linux"))]
            let marked = false;
            if !marked {
                mark_each_close_on_exec(open_max);
            }
            Ok(())
        });
    }
    crate::fork_lock::forking(|| cmd.spawn()).with_context(|| format!("start {program} on a PTY"))
}

/// The `SHELL` a program is given when spyc has none to pass on.
pub(in crate::pane) fn users_shell() -> OsString {
    login_shell(rustix::process::getuid().as_raw())
}

/// The shell the password database has for user `uid`, else `/bin/sh` when it
/// has none that can run: what portable-pty's `get_shell` answers. That one
/// calls `getpwuid`, whose answer lies in a buffer every caller shares: on
/// musl, starts on two threads at once crashed spyc (#1325). `uzers` calls
/// `getpwuid_r`, with a buffer of its own for each call.
fn login_shell(uid: u32) -> OsString {
    use uzers::os::unix::UserExt;
    runnable_or_sh(uzers::get_user_by_uid(uid).map(|user| user.shell().into()))
}

/// `shell` when it can run, else `/bin/sh`.
fn runnable_or_sh(shell: Option<OsString>) -> OsString {
    shell
        .filter(|shell| rustix::fs::access(Path::new(shell), Access::EXEC_OK).is_ok())
        .unwrap_or_else(|| "/bin/sh".into())
}

/// Mark every descriptor from 3 to below `open_max` close-on-exec, where
/// `close_range` can't. Runs in a forked child: it only calls `fcntl`.
pub(super) fn mark_each_close_on_exec(open_max: i32) {
    for fd in 3..open_max {
        // SAFETY: `fcntl(F_SETFD)` takes no pointer and is async-signal-safe;
        // on a number that is no descriptor it fails with `EBADF`.
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
}

/// One past the highest descriptor this process may hold: the bound of
/// [`mark_each_close_on_exec`] and of `own_fds`' walk.
pub(super) fn open_max() -> i32 {
    rustix::process::getrlimit(rustix::process::Resource::Nofile)
        .current
        .and_then(|n| i32::try_from(n).ok())
        .unwrap_or(i32::MAX)
        .min(1 << 20)
}

/// `program` as portable-pty's `search_path` finds it: a name with a `/`
/// as given (from `dir` when relative), a bare name along `path`, each
/// entry from `dir`. Found here, a program that can't run fails the start
/// with the reason, instead of a child that can't say why it ended.
fn resolve(program: &Path, dir: &Path, path: Option<&OsString>) -> anyhow::Result<PathBuf> {
    if program.components().count() > 1 || program.is_absolute() {
        let found = dir.join(program);
        return match unrunnable(&found) {
            None => Ok(found),
            Some(why) => anyhow::bail!("can't run {}: it {why}", found.display()),
        };
    }
    let path = path.context("no PATH to find the program on")?;
    let mut passed = Vec::new();
    for candidate in std::env::split_paths(path).map(|entry| dir.join(entry).join(program)) {
        match unrunnable(&candidate) {
            None => return Ok(candidate),
            Some(MISSING) => {}
            Some(why) => passed.push(format!("{} {why}", candidate.display())),
        }
    }
    if passed.is_empty() {
        anyhow::bail!("{} isn't on PATH", program.display());
    }
    anyhow::bail!(
        "no {} on PATH can run: {}",
        program.display(),
        passed.join("; ")
    )
}

/// Why [`unrunnable`] finds nothing at a path: nothing there, or a file where
/// the path has a directory.
const MISSING: &str = "doesn't exist";

/// Why `path` can't be run, or `None` when it can.
fn unrunnable(path: &Path) -> Option<&'static str> {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    match std::fs::metadata(path) {
        Err(e) if matches!(e.kind(), NotFound | NotADirectory) => Some(MISSING),
        Err(_) => Some("can't be read"),
        Ok(meta) if meta.is_dir() => Some("is a directory"),
        Ok(_) if rustix::fs::access(path, Access::EXEC_OK).is_err() => Some("isn't executable"),
        Ok(_) => None,
    }
}

impl MasterPty for NativeMaster {
    fn resize(&self, size: PtySize) -> anyhow::Result<()> {
        rustix::termios::tcsetwinsize(&self.fd, winsize(size)).context("resize the PTY")
    }

    fn get_size(&self) -> anyhow::Result<PtySize> {
        let size = rustix::termios::tcgetwinsize(&self.fd).context("read the PTY's size")?;
        Ok(PtySize {
            rows: size.ws_row,
            cols: size.ws_col,
            pixel_width: size.ws_xpixel,
            pixel_height: size.ws_ypixel,
        })
    }

    fn try_clone_reader(&self) -> anyhow::Result<Box<dyn Read + Send>> {
        Ok(Box::new(Reader(File::from(self.fd.try_clone()?))))
    }

    fn take_writer(&self) -> anyhow::Result<Box<dyn Write + Send>> {
        anyhow::ensure!(
            !self.took_writer.replace(true),
            "the PTY's writer was taken"
        );
        Ok(Box::new(Writer(File::from(self.fd.try_clone()?))))
    }

    fn process_group_leader(&self) -> Option<libc::pid_t> {
        rustix::termios::tcgetpgrp(&self.fd)
            .ok()
            .map(|pid| pid.as_raw_nonzero().get())
    }

    fn as_raw_fd(&self) -> Option<std::os::fd::RawFd> {
        Some(self.fd.as_raw_fd())
    }

    fn tty_name(&self) -> Option<PathBuf> {
        Some(self.tty_name.clone())
    }
}

/// The master's output. `EIO` is how a PTY says its slave is closed: the end.
struct Reader(File);

impl Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self.0.read(buf) {
            Err(e) if e.raw_os_error() == Some(libc::EIO) => Ok(0),
            read => read,
        }
    }
}

/// The master's input. Dropped, it sends a newline and the terminal's
/// end-of-file character, as portable-pty's writer does.
struct Writer(File);

impl Write for Writer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        if let Ok(termios) = rustix::termios::tcgetattr(&self.0) {
            let eof = termios.special_codes[SpecialCodeIndex::VEOF];
            if eof != 0 {
                let _ = self.0.write_all(&[b'\n', eof]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use rustix::io::{FdFlags, fcntl_getfd};

    use super::*;

    /// #1844: both ends of the PTY are close-on-exec, read back from the
    /// descriptors `open` returns.
    #[test]
    fn both_ends_of_a_pty_are_close_on_exec() {
        let (master, slave) = open(PtySize::default()).expect("open a PTY");
        for (end, fd) in [("master", &*master.fd), ("slave", &slave)] {
            let flags = fcntl_getfd(fd).expect("read the descriptor's flags");
            assert!(
                flags.contains(FdFlags::CLOEXEC),
                "the {end} isn't close-on-exec"
            );
        }
    }

    /// A directory holding `dir/`, a file `plain` that can't run, and a
    /// script `run` that can.
    fn programs() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("a directory of programs");
        std::fs::create_dir(dir.path().join("dir")).expect("a directory");
        for (name, mode) in [("plain", 0o644), ("run", 0o755)] {
            let path = dir.path().join(name);
            crate::fork_lock::write_file(&path, "#!/bin/sh\n").expect("write a program");
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode))
                .expect("set its mode");
        }
        dir
    }

    fn failure(program: &str, dir: &Path, path: &str) -> String {
        let err = resolve(program.as_ref(), dir, Some(&path.into())).expect_err("no program");
        format!("{err:#}")
    }

    /// A start that can't find its program says why, as portable-pty's did.
    #[test]
    fn a_program_that_cannot_run_says_why() {
        let tmp = programs();
        let dir = tmp.path();
        assert!(failure("./dir", dir, "").contains("is a directory"));
        assert!(failure("./plain", dir, "").contains("isn't executable"));
        assert!(failure("./gone", dir, "").contains("doesn't exist"));
        let on_path = failure("plain", Path::new("/"), &dir.display().to_string());
        assert!(on_path.contains("plain isn't executable"), "{on_path}");
        let path = dir.as_os_str().to_os_string();
        let found = resolve("run".as_ref(), Path::new("/"), Some(&path)).expect("run is on PATH");
        assert_eq!(found, dir.join("run"));
    }

    /// Each user in `/etc/passwd` gets the shell listed there. macOS keeps its
    /// users in Directory Services, not in the file.
    #[cfg(target_os = "linux")]
    #[test]
    fn each_listed_user_gets_the_shell_listed() {
        let passwd = std::fs::read_to_string("/etc/passwd").expect("read /etc/passwd");
        let mut listed = std::collections::BTreeMap::new();
        for user in passwd.lines().map(|l| l.split(':').collect::<Vec<_>>()) {
            if let [_, _, uid, _, _, _, shell] = user[..] {
                let uid: u32 = uid.parse().expect("a uid");
                // The first entry of a uid is the one a lookup finds.
                listed
                    .entry(uid)
                    .or_insert_with(|| runnable_or_sh(Some(shell.into())));
            }
        }
        assert!(
            listed.values().any(|shell| shell != "/bin/sh"),
            "premise: a user has another shell than the fallback: {listed:?}"
        );
        for (uid, shell) in &listed {
            assert_eq!(login_shell(*uid), *shell, "user {uid}");
        }
    }

    /// A listed shell that can't run, or none, gives `/bin/sh`.
    #[test]
    fn a_listed_shell_that_cannot_run_gives_sh() {
        let tmp = programs();
        let shell = |name: &str| Some(tmp.path().join(name).into_os_string());
        assert_eq!(runnable_or_sh(shell("run")), shell("run").expect("run"));
        for unrunnable in [shell("plain"), shell("gone"), Some("".into()), None] {
            assert_eq!(runnable_or_sh(unrunnable), "/bin/sh");
        }
    }

    /// A program not on PATH is named, and the entries it isn't in aren't.
    #[test]
    fn a_program_missing_from_path_names_no_entry() {
        let tmp = programs();
        let path = format!("/no/such/entry:{}", tmp.path().display());
        let err = failure("gone", Path::new("/"), &path);
        assert_eq!(err, "gone isn't on PATH");
    }

    /// A PATH entry that is a file holds no program: it is skipped as a
    /// missing entry is, never named as one that can't be read (#1870).
    #[test]
    fn a_path_entry_that_is_a_file_is_skipped_as_missing() {
        let tmp = programs();
        let dir = tmp.path().display();
        let path = format!("{dir}/plain:{dir}");
        assert_eq!(failure("gone", Path::new("/"), &path), "gone isn't on PATH");
        let found = resolve("run".as_ref(), Path::new("/"), Some(&path.into()))
            .expect("run is on PATH, after the file");
        assert_eq!(found, tmp.path().join("run"));
    }

    /// Why the start of `argv` on a PTY fails.
    fn refusal(argv: &[String]) -> String {
        let (_master, slave) = open(PtySize::default()).expect("open a PTY");
        match spawn(&slave, argv, Path::new("/"), &[]) {
            Err(e) => format!("{e:#}"),
            Ok(mut child) => {
                let end = child.wait().expect("reap the child");
                panic!("the start of a program that can't run succeeded; its child ended: {end}")
            }
        }
    }

    /// The kernel refuses a program some process holds open for writing: the
    /// start fails and says so (#1889). macOS runs such a program.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_program_open_for_writing_fails_its_start_with_the_reason() {
        let tmp = programs();
        let run = tmp.path().join("run");
        let writer = std::fs::OpenOptions::new()
            .append(true)
            .open(&run)
            .expect("hold the program open for writing");
        let why = refusal(&[run.display().to_string()]);
        drop(writer);
        assert!(why.contains("Text file busy"), "{why}");
    }

    /// An argument longer than the kernel takes: over Linux's 128 KiB for
    /// one, and macOS's 1 MiB for all of them (#1889).
    #[test]
    fn an_argument_exec_refuses_fails_its_start_with_the_reason() {
        let why = refusal(&["/bin/sh".to_string(), "a".repeat((1 << 20) + 1)]);
        assert!(why.contains("Argument list too long"), "{why}");
    }

    /// A script whose interpreter isn't there is an executable file, so only
    /// `exec` finds that it can't run (#1889).
    #[test]
    fn a_script_with_no_interpreter_fails_its_start_with_the_reason() {
        let tmp = programs();
        let script = tmp.path().join("script");
        crate::fork_lock::write_program(&script, "#!/no/such/interpreter\n")
            .expect("write a script");
        let script = script.display().to_string();
        let why = refusal(std::slice::from_ref(&script));
        assert_eq!(
            why,
            format!("start {script} on a PTY: No such file or directory (os error 2)")
        );
    }
}
