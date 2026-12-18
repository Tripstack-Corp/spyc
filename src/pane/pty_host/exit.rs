//! A host's program's end, digested for the capture and task finalizers.

use super::ProgramEnd;

/// MVU Phase 5 PR8: the digested outcome of a bounded exit reap
/// ([`super::PtyHost::reap_exit`]), as the capture/task finalizers show it.
#[derive(Debug)]
pub enum ExitOutcome {
    /// The child was reaped: how it ended. Never `exit_code()` alone, which
    /// reads 1 for a signal and for every end a jar has no exit for.
    Ended(ProgramEnd),
    /// `wait()` returned `Err` — only the task path renders this
    /// (`"error: {msg}"` → `TaskStatus::Crashed`).
    Errored(String),
}

/// MVU Phase 5 PR8: pure digest of a reaped child status into an
/// [`ExitOutcome`] — split out of [`super::PtyHost::reap_exit`] so the
/// mapping is unit-testable without spawning a subprocess (the
/// reap itself just supplies the `try_wait`-cached status or one
/// `wait()`).
pub(super) fn digest_exit(reaped: std::io::Result<portable_pty::ExitStatus>) -> ExitOutcome {
    match reaped {
        Ok(status) => ExitOutcome::Ended(ProgramEnd::of(&status)),
        Err(e) => ExitOutcome::Errored(e.to_string()),
    }
}
