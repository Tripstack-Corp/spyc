//! A host's program's end, digested for the capture and task finalizers.

/// MVU Phase 5 PR8: the digested outcome of a bounded exit reap
/// ([`super::PtyHost::reap_exit`]). Carries the few facts the capture/task
/// finalizers need to reproduce their exact status strings.
#[derive(Debug)]
pub enum ExitOutcome {
    /// The child was reaped with a status. `code` is `exit_code()`;
    /// `success` is `status.success()` (NOT `code == 0` — portable_pty
    /// maps signal deaths to `success() == false`). Captures hardcode
    /// `"exit 0"` on `success`.
    Exited { code: u32, success: bool },
    /// `wait()` returned `Err` — only the task path renders this
    /// (`"error: {msg}"` → `TaskStatus::Crashed`).
    Errored(String),
}

/// MVU Phase 5 PR8: pure digest of a reaped child status into an
/// [`ExitOutcome`] — split out of [`super::PtyHost::reap_exit`] so the code/
/// success mapping is unit-testable without spawning a subprocess (the
/// reap itself just supplies the `try_wait`-cached status or one
/// `wait()`).
pub(super) fn digest_exit(reaped: std::io::Result<portable_pty::ExitStatus>) -> ExitOutcome {
    match reaped {
        Ok(status) => ExitOutcome::Exited {
            code: status.exit_code(),
            success: status.success(),
        },
        Err(e) => ExitOutcome::Errored(e.to_string()),
    }
}
