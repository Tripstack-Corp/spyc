//! A child that starts with only the descriptors it's handed (#1614).
//!
//! On macOS a new socket or pipe isn't close-on-exec until a moment after
//! it's made: there's no `SOCK_CLOEXEC`, so std sets the flag with a second
//! call. A child that another thread starts in that moment inherits it. spyc
//! starts its jars this way: a jar lives a long time, and the other side of a
//! connection it holds a copy of never sees it close. On macOS a child
//! therefore starts through `posix_spawn` with `POSIX_SPAWN_CLOEXEC_DEFAULT`,
//! which hands it its standard input, output and error and nothing else.
//! Elsewhere it's std's `Command`: Linux makes each descriptor close-on-exec
//! as it makes it.
//!
//! Like std, the child keeps this process's signal mask and gets `SIGPIPE`
//! at its default; `pty-child` empties the program's mask before it runs it.
//! No working directory can be set here (nix has no
//! `addchdir`): a jar is told its program's in its start, and the jar starts
//! the program with std's `Command`, which can.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;

/// What to start: a program, its arguments and environment, and its
/// standard input, output and error. A stream that isn't given is
/// `/dev/null`, never this process's own.
pub struct Spawn {
    program: PathBuf,
    arg0: Option<OsString>,
    args: Vec<OsString>,
    env: Vec<(OsString, OsString)>,
    unset: Vec<OsString>,
    stdio: [Option<OwnedFd>; 3],
}

impl Spawn {
    /// `program`, a jar, with this process's environment but for the debug
    /// knobs (`knobs::passed_on`), and the jar's own knobs this process has
    /// (`knobs::for_jar`), which a test asks a jar for through its spyc.
    pub fn new(program: impl AsRef<Path>) -> Self {
        Self {
            program: program.as_ref().to_path_buf(),
            arg0: None,
            args: Vec::new(),
            env: crate::knobs::for_jar()
                .into_iter()
                .map(|(k, v)| (k.into(), v))
                .collect(),
            unset: Vec::new(),
            stdio: [None, None, None],
        }
    }

    /// The name the child is given as `argv[0]`; the program's path if none.
    #[must_use]
    pub fn arg0(mut self, arg0: impl AsRef<OsStr>) -> Self {
        self.arg0 = Some(arg0.as_ref().to_os_string());
        self
    }

    #[must_use]
    pub fn arg(mut self, arg: impl AsRef<OsStr>) -> Self {
        self.args.push(arg.as_ref().to_os_string());
        self
    }

    #[must_use]
    pub fn args<I: IntoIterator<Item = S>, S: AsRef<OsStr>>(mut self, args: I) -> Self {
        self.args
            .extend(args.into_iter().map(|a| a.as_ref().to_os_string()));
        self
    }

    /// `key` set to `value` in the child's environment, in place of any
    /// value given it before.
    #[must_use]
    pub fn env(mut self, key: impl AsRef<OsStr>, value: impl AsRef<OsStr>) -> Self {
        self.env.retain(|(k, _)| k != key.as_ref());
        self.env
            .push((key.as_ref().to_os_string(), value.as_ref().to_os_string()));
        self.unset.retain(|k| k != key.as_ref());
        self
    }

    /// `key` kept out of the child's environment: neither inherited from
    /// this process nor given it before.
    #[must_use]
    pub fn env_remove(mut self, key: impl AsRef<OsStr>) -> Self {
        self.env.retain(|(k, _)| k != key.as_ref());
        self.unset.push(key.as_ref().to_os_string());
        self
    }

    #[must_use]
    pub fn stdin(mut self, fd: impl Into<OwnedFd>) -> Self {
        self.stdio[0] = Some(fd.into());
        self
    }

    #[must_use]
    pub fn stdout(mut self, fd: impl Into<OwnedFd>) -> Self {
        self.stdio[1] = Some(fd.into());
        self
    }

    #[must_use]
    pub fn stderr(mut self, fd: impl Into<OwnedFd>) -> Self {
        self.stdio[2] = Some(fd.into());
        self
    }

    /// Start it.
    ///
    /// # Errors
    /// The OS's refusal, as std's `Command::spawn` gives it: `NotFound` for
    /// a program that isn't there.
    pub fn spawn(self) -> io::Result<Child> {
        let inner = imp::spawn(self)?;
        Ok(Child {
            id: inner.id(),
            inner,
        })
    }

    /// The child's three streams, `/dev/null` where none was given.
    fn streams(&mut self) -> io::Result<[OwnedFd; 3]> {
        let null = File::options().read(true).write(true).open("/dev/null")?;
        let mut take = |i: usize| -> io::Result<OwnedFd> {
            match self.stdio[i].take() {
                Some(fd) => Ok(fd),
                None => Ok(null.try_clone()?.into()),
            }
        };
        Ok([take(0)?, take(1)?, take(2)?])
    }
}

/// A started child: std's `Child`, as much of it as a jar's starter uses.
#[derive(Debug)]
pub struct Child {
    id: u32,
    inner: imp::Child,
}

impl Child {
    /// Its pid.
    #[must_use]
    pub const fn id(&self) -> u32 {
        self.id
    }

    /// Its exit, reaped, if it has exited.
    ///
    /// # Errors
    /// The OS's, waiting.
    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.inner.try_wait()
    }

    /// Wait for it to exit, and reap it.
    ///
    /// # Errors
    /// The OS's, waiting.
    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        self.inner.wait()
    }

    /// `SIGKILL` it, unless it has been reaped: then its pid may be anyone's.
    ///
    /// # Errors
    /// The OS's, signalling.
    pub fn kill(&mut self) -> io::Result<()> {
        self.inner.kill()
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::{ExitStatus, Spawn, io};
    use nix::spawn::{PosixSpawnAttr, PosixSpawnFileActions, PosixSpawnFlags};
    use rustix::process::{Pid, Signal, WaitOptions, waitpid};
    use std::ffi::{CString, OsString};
    use std::os::fd::{AsRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::process::ExitStatusExt;

    #[derive(Debug)]
    pub(super) struct Child {
        pid: Pid,
        exited: Option<ExitStatus>,
    }

    fn c_string(s: &std::ffi::OsStr) -> io::Result<CString> {
        CString::new(s.as_bytes()).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))
    }

    pub(super) fn spawn(mut spawn: Spawn) -> io::Result<Child> {
        // Each stream as a descriptor above 2, so no `dup2` onto 0, 1 or 2
        // overwrites another's source before it is read.
        let streams = spawn
            .streams()?
            .map(|fd| rustix::io::fcntl_dupfd_cloexec(&fd, 3).map_err(io::Error::from));
        let streams: Vec<OwnedFd> = streams.into_iter().collect::<io::Result<_>>()?;
        let mut actions = PosixSpawnFileActions::init()?;
        for (target, fd) in (0..).zip(&streams) {
            actions.add_dup2(fd.as_raw_fd(), target)?;
        }
        let mut attr = PosixSpawnAttr::init()?;
        let mut sigpipe = nix::sys::signal::SigSet::empty();
        sigpipe.add(nix::sys::signal::Signal::SIGPIPE);
        attr.set_sigdefault(&sigpipe)?;
        attr.set_flags(
            PosixSpawnFlags::POSIX_SPAWN_SETSIGDEF
                | PosixSpawnFlags::from_bits_retain(POSIX_SPAWN_CLOEXEC_DEFAULT),
        )?;
        let program = c_string(spawn.program.as_os_str())?;
        let mut argv = vec![match &spawn.arg0 {
            Some(arg0) => c_string(arg0)?,
            None => program.clone(),
        }];
        for arg in &spawn.args {
            argv.push(c_string(arg)?);
        }
        let mut env: Vec<(OsString, OsString)> = std::env::vars_os()
            .filter(|(k, _)| !spawn.env.iter().any(|(set, _)| set == k))
            .filter(|(k, _)| !spawn.unset.contains(k))
            .filter(|(k, _)| crate::knobs::passed_on(k))
            .collect();
        env.append(&mut spawn.env);
        let envp = env
            .iter()
            .map(|(k, v)| {
                let mut kv = k.clone();
                kv.push("=");
                kv.push(v);
                c_string(&kv)
            })
            .collect::<io::Result<Vec<_>>>()?;
        let pid = if spawn.program.as_os_str().as_bytes().contains(&b'/') {
            nix::spawn::posix_spawn(program.as_c_str(), &actions, &attr, &argv, &envp)
        } else {
            nix::spawn::posix_spawnp(&program, &actions, &attr, &argv, &envp)
        }?;
        let pid = Pid::from_raw(pid.as_raw())
            .ok_or_else(|| io::Error::other("posix_spawn gave no pid"))?;
        Ok(Child { pid, exited: None })
    }

    /// Apple's `<spawn.h>` flag that closes every descriptor no file action
    /// names; nix's flags don't name it.
    const POSIX_SPAWN_CLOEXEC_DEFAULT: i32 = 0x4000;

    impl Child {
        pub(super) const fn id(&self) -> u32 {
            self.pid.as_raw_nonzero().get().unsigned_abs()
        }

        fn reap(&mut self, options: WaitOptions) -> io::Result<Option<ExitStatus>> {
            if let Some(status) = self.exited {
                return Ok(Some(status));
            }
            loop {
                match waitpid(Some(self.pid), options) {
                    Ok(Some((_, status))) => {
                        let status = ExitStatus::from_raw(status.as_raw());
                        self.exited = Some(status);
                        return Ok(Some(status));
                    }
                    Ok(None) => return Ok(None),
                    Err(rustix::io::Errno::INTR) => {}
                    Err(e) => return Err(e.into()),
                }
            }
        }

        pub(super) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
            self.reap(WaitOptions::NOHANG)
        }

        pub(super) fn wait(&mut self) -> io::Result<ExitStatus> {
            self.reap(WaitOptions::empty())?
                .ok_or_else(|| io::Error::other("waitpid returned no status"))
        }

        pub(super) fn kill(&mut self) -> io::Result<()> {
            if self.try_wait()?.is_some() {
                return Ok(());
            }
            rustix::process::kill_process(self.pid, Signal::KILL).map_err(io::Error::from)
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::{ExitStatus, Spawn, io};
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    #[derive(Debug)]
    pub(super) struct Child(std::process::Child);

    pub(super) fn spawn(mut spawn: Spawn) -> io::Result<Child> {
        let [stdin, stdout, stderr] = spawn.streams()?;
        let mut cmd = Command::new(&spawn.program);
        if let Some(arg0) = &spawn.arg0 {
            cmd.arg0(arg0);
        }
        crate::knobs::scrub(&mut cmd);
        for key in &spawn.unset {
            cmd.env_remove(key);
        }
        cmd.args(&spawn.args)
            .envs(spawn.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::from(stdin))
            .stdout(Stdio::from(stdout))
            .stderr(Stdio::from(stderr));
        cmd.spawn().map(Child)
    }

    impl Child {
        pub(super) fn id(&self) -> u32 {
            self.0.id()
        }

        pub(super) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
            self.0.try_wait()
        }

        pub(super) fn wait(&mut self) -> io::Result<ExitStatus> {
            self.0.wait()
        }

        pub(super) fn kill(&mut self) -> io::Result<()> {
            self.0.kill()
        }
    }
}

#[cfg(test)]
#[cfg(target_os = "macos")]
mod tests {
    use super::*;

    /// Whether process `pid` holds `path` open.
    fn holds(pid: u32, path: &Path) -> bool {
        let out = std::process::Command::new("lsof")
            .args(["-a", "-p", &pid.to_string(), "-Fn"])
            .output()
            .expect("lsof runs");
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .any(|l| l.strip_prefix('n') == Some(&*path.to_string_lossy()))
    }

    /// A child gets what it's handed and nothing else of this process's, even
    /// a file that isn't close-on-exec, as a new socket isn't for a moment.
    #[test]
    fn a_child_keeps_only_what_its_handed() {
        let dir = std::env::temp_dir().canonicalize().unwrap();
        let (stray, handed) = (
            dir.join(format!("spawn-stray-{}", std::process::id())),
            dir.join(format!("spawn-handed-{}", std::process::id())),
        );
        let file = File::create(&stray).unwrap();
        rustix::io::fcntl_setfd(&file, rustix::io::FdFlags::empty()).unwrap();
        let spawned = Spawn::new("/bin/sleep")
            .arg("30")
            .stdout(File::create(&handed).unwrap())
            .spawn();
        rustix::io::fcntl_setfd(&file, rustix::io::FdFlags::CLOEXEC).unwrap();
        let mut child = spawned.unwrap();
        let (kept, got) = (holds(child.id(), &stray), holds(child.id(), &handed));
        child.kill().unwrap();
        child.wait().unwrap();
        let _ = std::fs::remove_file(&stray);
        let _ = std::fs::remove_file(&handed);
        assert!(got, "the child hasn't the output it was handed");
        assert!(!kept, "the child keeps a file it wasn't handed");
    }
}
