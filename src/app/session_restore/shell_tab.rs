//! The one tab a copy of a session saved elsewhere starts though spyc didn't
//! build its command (#1848, the owner's ruling of 2026-12-14): the
//! person's own shell, its saved command exactly `$SHELL` or `$SHELL`'s bare
//! name, with nothing else on the line once spaces are trimmed from both
//! ends. spyc parses no argument: anything else is held.

#[cfg(test)]
thread_local! {
    static LOGIN_SHELL: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Run `run` with `shell` as this machine's `$SHELL`, as the restore reads
/// it. A test that sets none reads none.
#[cfg(test)]
pub(in crate::app) fn with_login_shell<T>(shell: Option<&str>, run: impl FnOnce() -> T) -> T {
    let previous = LOGIN_SHELL.with(|value| value.replace(shell.map(str::to_owned)));
    let _reset = std::mem::DropGuard::new(previous, |previous| {
        LOGIN_SHELL.with(|value| *value.borrow_mut() = previous);
    });
    run()
}
