//! A pane's PTY of spyc's own (#1334). Its master and slave are close-on-exec
//! from the call that opens each, so a child that another thread starts while
//! a pane opens can't get either, and keep the program's terminal open after
//! the program ends. portable-pty's `openpty` marked them close-on-exec only
//! after opening them, and spawns only on a slave it opened itself, so spyc
//! opens the PTY and starts the program here. portable-pty's `MasterPty` and
//! `Child` stay the interface the rest of the pane uses.
//!
//! The program starts through spyc's own binary, as `spyc --pty-child …`
//! ([`pty_child`]), which leads a session of its own, takes the PTY as its
//! controlling terminal and `exec`s the program, as the jar's `pty-child`
//! does. So std starts it with `posix_spawn` and no `pre_exec`: a
//! `pre_exec` makes std fork, and on macOS std then waits on a status pipe it
//! marks close-on-exec only after making it, which a child another thread
//! starts in that moment can hold, holding the start with it. The `exec`s
//! reset the handlers spyc installs to their defaults. What spyc ignores
//! (`SIGTTOU`) stays ignored, and the program inherits the spawning thread's
//! signal mask, which spyc never blocks. Descriptors spyc opened are
//! close-on-exec, as std opens them. A descriptor a library left without it
//! reaches the program, where portable-pty closed every one past the
//! standard streams.
//!
//! `SHELL` and `HOME`, when spyc's environment lacks them, come from the
//! password database through `getpwuid_r` (#1325).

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
    let mut cmd = std::process::Command::new(helper()?);
    cmd.args(helper_args(&resolved, program, &argv[1..]))
        .current_dir(&dir);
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

/// The arguments [`pty_child`] takes, in their frozen layout: `--pty-child
/// RESOLVED ARGV0 [ARGS…]`. A pane's program and the spyc that starts it can
/// be different builds only where the helper isn't the running image, but
/// the layout is never changed: [`pty_child`] reads it in the same order.
fn helper_args(resolved: &Path, argv0: &str, rest: &[String]) -> Vec<OsString> {
    [
        OsString::from(PTY_CHILD),
        resolved.as_os_str().to_owned(),
        OsString::from(argv0),
    ]
    .into_iter()
    .chain(rest.iter().map(OsString::from))
    .collect()
}

/// spyc's first argument when it runs as [`pty_child`].
pub const PTY_CHILD: &str = "--pty-child";

/// `spyc --pty-child PROGRAM ARGV0 [ARGS…]`, the frozen layout
/// [`helper_args`] builds, with the PTY's slave on standard
/// input, output and error: a session of its own, the PTY as its controlling
/// terminal, then `PROGRAM` in this process's place, as `ARGV0`.
pub fn pty_child(args: &[OsString]) -> anyhow::Result<()> {
    let [program, arg0, rest @ ..] = args else {
        bail!("{PTY_CHILD}: no program");
    };
    rustix::process::setsid().context("setsid")?;
    rustix::process::ioctl_tiocsctty(rustix::stdio::stdin()).context("TIOCSCTTY")?;
    let err = std::process::Command::new(program)
        .arg0(arg0)
        .args(rest)
        .exec();
    Err(anyhow::anyhow!("{}: {err}", Path::new(program).display()))
}

/// The binary [`spawn`] starts the program through: the spyc that is
/// running. On Linux `/proc/self/exe`, which is always the running image.
/// Elsewhere the image [`pin_running_image`] pinned at startup, so an
/// install that replaces or removes spyc's file changes nothing for the
/// tabs this spyc starts.
#[cfg(not(test))]
fn helper() -> anyhow::Result<PathBuf> {
    if cfg!(target_os = "linux") {
        return Ok(PathBuf::from("/proc/self/exe"));
    }
    PINNED
        .get_or_init(|| {
            let exe =
                std::env::current_exe().map_err(|e| unpinned(Path::new("spyc"), &e.to_string()))?;
            pin(&exe, &pin_dirs())
        })
        .clone()
        .map_err(anyhow::Error::msg)
}

/// The running image, pinned: where it is, or why it couldn't be.
#[cfg(not(test))]
static PINNED: std::sync::OnceLock<Result<PathBuf, String>> = std::sync::OnceLock::new();

/// Pin the running image at startup, on a thread of its own, so the first
/// tab needn't wait for it. Nothing to do on Linux.
pub fn pin_running_image() {
    if cfg!(target_os = "linux") || cfg!(test) {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("pin-spyc".into())
        .spawn(|| {
            #[cfg(not(test))]
            let _ = helper();
        });
}

/// Where the running image is pinned, in order: a hard link in the runtime
/// directory (`XDG_RUNTIME_DIR`, else `TMPDIR`), else a copy in the cache
/// (`XDG_CACHE_HOME`, else `~/.cache`), each under `spyc-self`.
#[cfg(not(test))]
fn pin_dirs() -> Vec<(PathBuf, Pin)> {
    let nonempty = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let runtime = nonempty("XDG_RUNTIME_DIR").or_else(|| nonempty("TMPDIR"));
    let cache = nonempty("XDG_CACHE_HOME").or_else(|| nonempty("HOME").map(|h| h.join(".cache")));
    runtime
        .map(|d| (d.join("spyc-self"), Pin::Link))
        .into_iter()
        .chain(cache.map(|d| (d.join("spyc").join("self"), Pin::Copy)))
        .collect()
}

/// How a pinned image is made.
#[derive(Clone, Copy)]
enum Pin {
    /// A hard link: the image's own inode, which outlives a replaced file.
    Link,
    /// A copy, for a directory on another filesystem.
    Copy,
}

/// Pin `exe`, the running image, in the first of `dirs` that takes it: the
/// pinned path, checked to be this build by its `--version`.
fn pin(exe: &Path, dirs: &[(PathBuf, Pin)]) -> Result<PathBuf, String> {
    let name: String = format!("spyc-{}", crate::VERSION)
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let mut why = Vec::new();
    for (dir, how) in dirs {
        match pin_in(exe, dir, &name, *how) {
            Ok(pinned) => return Ok(pinned),
            Err(e) => why.push(format!("{}: {e}", dir.display())),
        }
    }
    if why.is_empty() {
        why.push("no runtime or cache directory".into());
    }
    Err(unpinned(exe, &why.join("; ")))
}

/// What a tab says when spyc can't start its program through itself.
fn unpinned(exe: &Path, why: &str) -> String {
    format!(
        "spyc can't start this tab's program through its own binary at {} ({why}); \
         it may have been replaced or removed since spyc started: restart spyc",
        exe.display()
    )
}

/// Pin `exe` as `dir/name`, a directory only this user can write.
fn pin_in(exe: &Path, dir: &Path, name: &str, how: Pin) -> Result<PathBuf, String> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    let _ = std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir);
    let meta = std::fs::symlink_metadata(dir).map_err(|e| e.to_string())?;
    if !meta.is_dir()
        || meta.uid() != rustix::process::getuid().as_raw()
        || meta.mode() & 0o077 != 0
    {
        return Err("not a directory only this user can write".into());
    }
    let pinned = dir.join(name);
    if this_build(&pinned) {
        return Ok(pinned);
    }
    let fresh = dir.join(format!("{name}.{}", std::process::id()));
    let _ = std::fs::remove_file(&fresh);
    match how {
        Pin::Link => std::fs::hard_link(exe, &fresh).map_err(|e| e.to_string())?,
        Pin::Copy => {
            std::fs::copy(exe, &fresh).map_err(|e| e.to_string())?;
            std::fs::set_permissions(&fresh, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| e.to_string())?;
        }
    }
    std::fs::rename(&fresh, &pinned).map_err(|e| e.to_string())?;
    if this_build(&pinned) {
        Ok(pinned)
    } else {
        Err(format!("{} isn't this build of spyc", pinned.display()))
    }
}

/// Whether `path` runs as this build: its `--version` names it.
fn this_build(path: &Path) -> bool {
    std::process::Command::new(path)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).contains(crate::VERSION))
}

/// Test-only: as if spyc had started from `exe`, with `runtime` its runtime
/// directory. Set in a process of its own: every start in the process uses it.
#[cfg(test)]
static STARTED_FROM: std::sync::Mutex<Option<(PathBuf, PathBuf)>> = std::sync::Mutex::new(None);

#[cfg(test)]
fn start_from_for_test(exe: &Path, runtime: &Path) {
    *STARTED_FROM
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) =
        Some((exe.to_path_buf(), runtime.to_path_buf()));
    // spyc pins its image as it starts.
    let _ = helper();
}

/// Under test, the running binary is the test harness, which has no
/// `--pty-child`: the spyc binary built beside it, as the jar's tests find
/// `spyc-jar`, or the one [`start_from_for_test`] names.
#[cfg(test)]
fn helper() -> anyhow::Result<PathBuf> {
    let started = STARTED_FROM
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    if let Some((exe, runtime)) = started {
        static PINNED_FOR_TEST: std::sync::OnceLock<Result<PathBuf, String>> =
            std::sync::OnceLock::new();
        return PINNED_FOR_TEST
            .get_or_init(|| pin(&exe, &[(runtime.join("spyc-self"), Pin::Link)]))
            .clone()
            .map_err(anyhow::Error::msg);
    }
    std::env::current_exe()
        .context("the test binary")?
        .ancestors()
        .skip(1)
        .map(|d| d.join("spyc"))
        .find(|p| p.is_file())
        .context("a built spyc beside the test binary: `cargo test --all-targets` builds it")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Set in the copy of the test binary that runs [`started_from_a_replaced_file`].
    const REPLACED: &str = "SPYC_TEST_PTY_HELPER_REPLACED";

    /// The spyc built beside the test binary.
    fn built_spyc() -> PathBuf {
        std::env::current_exe()
            .unwrap()
            .ancestors()
            .skip(1)
            .map(|d| d.join("spyc"))
            .find(|p| p.is_file())
            .expect("a built spyc beside the test binary")
    }

    /// Set in the copy of the test binary that runs [`started_beside_another_build`]
    /// or [`started_after_the_pin_went`]: the directory it works in.
    const SHARED: &str = "SPYC_TEST_PTY_PIN_SHARED";

    /// Run `name` in a copy of the test binary with `REPLACED` set to `how`:
    /// what it printed, and whether it passed.
    fn in_a_process_of_its_own(name: &str, how: &str) -> (bool, String) {
        in_a_process_sharing(name, how, None)
    }

    /// [`in_a_process_of_its_own`], with `SHARED` set to `shared`.
    fn in_a_process_sharing(name: &str, how: &str, shared: Option<&Path>) -> (bool, String) {
        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
        if let Some(shared) = shared {
            cmd.env(SHARED, shared);
        }
        let out = cmd
            .args([
                "--exact",
                &format!("pane::native_pty::tests::{name}"),
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(REPLACED, how)
            .output()
            .unwrap();
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (said.contains("1 passed"), said)
    }

    /// Run by the two tests below in a process of its own: spyc "starts" from
    /// a copy of itself, the copy is replaced as an install replaces it (or is
    /// gone, for `missing`), and a tab's program starts after.
    #[test]
    #[ignore = "run in a process of its own: it sets where spyc started from"]
    fn started_from_a_replaced_file() {
        let Some(how) = std::env::var_os(REPLACED) else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let install = tmp.path().join("bin");
        let runtime = tmp.path().join("run");
        std::fs::create_dir_all(&install).unwrap();
        std::fs::create_dir_all(&runtime).unwrap();
        let exe = install.join("spyc");
        if how == "missing" {
            start_from_for_test(&exe, &runtime);
        } else {
            std::fs::copy(built_spyc(), &exe).unwrap();
            start_from_for_test(&exe, &runtime);
            // An install puts another file in its place by rename.
            let other = install.join("spyc.new");
            std::fs::write(&other, "#!/bin/sh\necho not-this-spyc\nexit 2\n").unwrap();
            std::fs::set_permissions(&other, std::os::unix::fs::PermissionsExt::from_mode(0o755))
                .unwrap();
            std::fs::rename(&other, &exe).unwrap();
        }
        start_a_tab();
    }

    /// Start a tab's `echo pinned-ok` and print what it said, or why it
    /// didn't start.
    fn start_a_tab() {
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
            "echo pinned-ok".to_string(),
        ];
        match spawn(&slave, Path::new("/"), &argv, &[]) {
            Ok(mut child) => {
                drop(slave);
                let mut said = Vec::new();
                master
                    .try_clone_reader()
                    .unwrap()
                    .read_to_end(&mut said)
                    .unwrap();
                let _ = child.wait();
                println!("program said: {:?}", String::from_utf8_lossy(&said));
            }
            Err(e) => println!("start failed: {e:#}"),
        }
    }

    /// Run by [`a_tab_never_starts_through_another_build_of_this_version`]
    /// in a process of its own: spyc "starts" from `SHARED/how`, pinning
    /// in `SHARED/pins`, and a tab's program starts.
    #[test]
    #[ignore = "run in a process of its own: it sets where spyc started from"]
    fn started_beside_another_build() {
        let (Some(how), Some(shared)) = (std::env::var_os(REPLACED), std::env::var_os(SHARED))
        else {
            return;
        };
        let shared = PathBuf::from(shared);
        start_from_for_test(&shared.join(how), &shared.join("pins"));
        start_a_tab();
    }

    /// Refuter round 3, R3-1: two builds of one version, one after the
    /// other, pinning in one directory. The second's tabs start through the
    /// second, never through what the first left there: `--version` names
    /// a commit, which two builds can share.
    #[test]
    #[ignore = "red until fix/pty-pin-identity-1334"]
    fn a_tab_never_starts_through_another_build_of_this_version() {
        let tmp = tempfile::tempdir().unwrap();
        let first = tmp.path().join("first");
        std::fs::write(
            &first,
            format!(
                "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'spyc {}'; else echo another-build; fi\n",
                crate::VERSION
            ),
        )
        .unwrap();
        std::fs::set_permissions(&first, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        std::fs::copy(built_spyc(), tmp.path().join("second")).unwrap();
        let (passed, said) =
            in_a_process_sharing("started_beside_another_build", "first", Some(tmp.path()));
        assert!(passed, "{said}");
        let (passed, said) =
            in_a_process_sharing("started_beside_another_build", "second", Some(tmp.path()));
        assert!(
            passed && said.contains("pinned-ok") && !said.contains("another-build"),
            "{said}"
        );
    }

    /// Run by [`a_tab_whose_pin_went_says_to_restart_spyc`] in a process of
    /// its own: spyc pins its image in `SHARED/pins`, every file there
    /// goes, as a cleaner of old files takes them, and a tab's program starts.
    #[test]
    #[ignore = "run in a process of its own: it sets where spyc started from"]
    fn started_after_the_pin_went() {
        let Some(shared) = std::env::var_os(SHARED) else {
            return;
        };
        let shared = PathBuf::from(shared);
        let exe = shared.join("spyc");
        std::fs::copy(built_spyc(), &exe).unwrap();
        let pins = shared.join("pins");
        start_from_for_test(&exe, &pins);
        let mut dirs = vec![pins];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.symlink_metadata().unwrap().is_dir() {
                    dirs.push(path);
                } else {
                    std::fs::remove_file(&path).unwrap();
                }
            }
        }
        start_a_tab();
    }

    /// Refuter round 3, R3-1: a pin that has gone since spyc made it leaves
    /// the tab saying to restart spyc, not a bare "not found".
    #[test]
    #[ignore = "red until fix/pty-pin-identity-1334"]
    fn a_tab_whose_pin_went_says_to_restart_spyc() {
        let tmp = tempfile::tempdir().unwrap();
        let (passed, said) =
            in_a_process_sharing("started_after_the_pin_went", "gone", Some(tmp.path()));
        assert!(
            passed && said.contains("start failed") && said.contains("restart spyc"),
            "{said}"
        );
    }

    /// Where a hard link can't be made, the running image is pinned as a copy
    /// checked to be this build; a file that isn't this build is refused.
    #[test]
    fn a_copy_pins_the_image_and_another_build_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = [(tmp.path().join("cache"), Pin::Copy)];
        let pinned = pin(&built_spyc(), &dirs).expect("a copy of this build pins");
        assert!(
            this_build(&pinned),
            "{} runs as this build",
            pinned.display()
        );
        let other = tmp.path().join("other");
        std::fs::write(&other, "#!/bin/sh\necho spyc 0.0.0\n").unwrap();
        std::fs::set_permissions(&other, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        let dirs = [(tmp.path().join("cache-other"), Pin::Copy)];
        let refused = pin(&other, &dirs).expect_err("another build is refused");
        assert!(refused.contains("restart spyc"), "{refused}");
    }

    /// The helper's argument layout is frozen: `--pty-child RESOLVED ARGV0
    /// [ARGS…]`, which [`pty_child`] reads.
    #[test]
    fn the_pty_child_argument_layout_is_frozen() {
        let args = helper_args(
            Path::new("/bin/sh"),
            "sh",
            &["-c".to_string(), "echo x".to_string()],
        );
        assert_eq!(
            args,
            ["--pty-child", "/bin/sh", "sh", "-c", "echo x"].map(OsString::from)
        );
    }

    /// #1334's helper across versions: a tab's program starts through the
    /// spyc that is running, even once an install has replaced the file it
    /// started from.
    #[test]
    fn a_tabs_program_starts_once_spycs_file_is_replaced() {
        let (passed, said) = in_a_process_of_its_own("started_from_a_replaced_file", "replaced");
        assert!(passed && said.contains("pinned-ok"), "{said}");
    }

    /// When spyc can't start a tab's program through itself, the tab says
    /// why and what to do.
    #[test]
    fn a_tab_whose_helper_cant_run_says_why() {
        let (passed, said) = in_a_process_of_its_own("started_from_a_replaced_file", "missing");
        assert!(
            passed && said.contains("start failed") && said.contains("restart spyc"),
            "{said}"
        );
    }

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
