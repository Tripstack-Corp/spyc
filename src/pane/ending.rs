//! How a program's end reads wherever spyc shows it: a tab's label (and so
//! `:events`), a capture's title, a task's title and its flash. A signal
//! that killed the program is named, never shown as the exit code 1 that a
//! status without a code stands in with. When nothing the program wrote was
//! read, that is said too: it ended before it could tell the user anything,
//! as one does that a system check kills before its first instruction.

/// The signal that killed a program, from its status: `signal N`, as a jar
/// reports one and a native start records one.
pub fn killed_by(status: &portable_pty::ExitStatus) -> Option<i32> {
    status.signal()?.strip_prefix("signal ")?.parse().ok()
}

/// What a program that `signal` killed reads as: `killed by SIGKILL`, with
/// `before it wrote anything` when nothing it wrote was read (`wrote`).
pub fn killed_words(signal: i32, wrote: bool) -> String {
    let name = name(signal).map_or_else(|| format!("signal {signal}"), str::to_string);
    if wrote {
        format!("killed by {name}")
    } else {
        format!("killed by {name} before it wrote anything")
    }
}

/// A signal's name, for those a program is killed by.
const fn name(signal: i32) -> Option<&'static str> {
    Some(match signal {
        libc::SIGHUP => "SIGHUP",
        libc::SIGINT => "SIGINT",
        libc::SIGQUIT => "SIGQUIT",
        libc::SIGILL => "SIGILL",
        libc::SIGTRAP => "SIGTRAP",
        libc::SIGABRT => "SIGABRT",
        libc::SIGBUS => "SIGBUS",
        libc::SIGFPE => "SIGFPE",
        libc::SIGKILL => "SIGKILL",
        libc::SIGUSR1 => "SIGUSR1",
        libc::SIGSEGV => "SIGSEGV",
        libc::SIGUSR2 => "SIGUSR2",
        libc::SIGPIPE => "SIGPIPE",
        libc::SIGALRM => "SIGALRM",
        libc::SIGTERM => "SIGTERM",
        libc::SIGXCPU => "SIGXCPU",
        libc::SIGXFSZ => "SIGXFSZ",
        libc::SIGVTALRM => "SIGVTALRM",
        libc::SIGPROF => "SIGPROF",
        libc::SIGSYS => "SIGSYS",
        _ => return None,
    })
}

/// MVU Phase 5 PR8: the digested outcome of a bounded exit reap
/// ([`super::pty_host::PtyHost::reap_exit`]). Carries the few facts the capture/task
/// finalizers need to reproduce their exact status strings.
#[derive(Debug)]
pub enum ExitOutcome {
    /// The child was reaped with a status. `code` is `exit_code()`;
    /// `success` is `status.success()` (NOT `code == 0` — portable_pty
    /// maps signal deaths to `success() == false`). Captures hardcode
    /// `"exit 0"` on `success`.
    Exited { code: u32, success: bool },
    /// A signal killed the program: what that reads as
    /// ([`killed_words`]), never an exit code.
    Killed(String),
    /// `wait()` returned `Err` — only the task path renders this
    /// (`"error: {msg}"` → `TaskStatus::Crashed`).
    Errored(String),
}

/// MVU Phase 5 PR8: pure digest of a reaped child status into an
/// [`ExitOutcome`] — split out of [`super::pty_host::PtyHost::reap_exit`] so the code/
/// success mapping is unit-testable without spawning a subprocess (the
/// reap itself just supplies the `try_wait`-cached status or one
/// `wait()`).
pub(super) fn digest_exit(
    reaped: std::io::Result<portable_pty::ExitStatus>,
    wrote: bool,
) -> ExitOutcome {
    match reaped {
        Ok(status) if let Some(signal) = killed_by(&status) => {
            ExitOutcome::Killed(killed_words(signal, wrote))
        }
        Ok(status) => ExitOutcome::Exited {
            code: status.exit_code(),
            success: status.success(),
        },
        Err(e) => ExitOutcome::Errored(e.to_string()),
    }
}

/// A program's output, noting once anything has been read from it: what
/// [`killed_words`]'s `wrote` is.
pub(super) struct Noting {
    pub(super) reader: Box<dyn std::io::Read + Send>,
    pub(super) wrote: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl std::io::Read for Noting {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.reader.read(buf)?;
        if n > 0 {
            self.wrote.store(true, std::sync::atomic::Ordering::Release);
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use portable_pty::ExitStatus;

    /// Only a status that names a signal by number is a kill: a jar's lost
    /// labels and an exit code aren't.
    #[test]
    fn a_kill_is_read_from_its_signal_number_only() {
        assert_eq!(killed_by(&ExitStatus::with_signal("signal 9")), Some(9));
        assert_eq!(killed_by(&ExitStatus::with_signal("jar lost")), None);
        assert_eq!(killed_by(&ExitStatus::with_signal("Killed: 9")), None);
        assert_eq!(killed_by(&ExitStatus::with_exit_code(1)), None);
    }

    /// A kill names its signal, and says when the program wrote nothing.
    #[test]
    fn a_kill_names_its_signal_and_a_silent_end() {
        assert_eq!(killed_words(libc::SIGKILL, true), "killed by SIGKILL");
        assert_eq!(
            killed_words(libc::SIGKILL, false),
            "killed by SIGKILL before it wrote anything"
        );
        assert_eq!(killed_words(99, true), "killed by signal 99");
    }
}
