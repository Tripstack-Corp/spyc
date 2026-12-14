//! The one tab a copy of a session saved elsewhere starts though spyc didn't
//! build its command (#1848, the owner's ruling of 2026-12-14): the
//! person's own shell, its saved command exactly `$SHELL` or `$SHELL`'s bare
//! name, with nothing else on the line once spaces are trimmed from both
//! ends. spyc parses no argument: anything else is held.

/// `$SHELL` as spyc's own environment has it on the machine the copy opens
/// on. Never a project's `:setenv` (`crate::envset::var`): a restored
/// project's comes from the machine it was saved on.
#[cfg(not(test))]
pub(super) fn login_shell() -> Option<String> {
    std::env::var("SHELL").ok()
}

/// Under test, the `$SHELL` [`with_login_shell`] set, else none.
#[cfg(test)]
pub(super) fn login_shell() -> Option<String> {
    LOGIN_SHELL.with(|shell| shell.borrow().clone())
}

/// Whether `command`, trimmed of spaces at both ends, is exactly `shell` or
/// its bare name (its last path component). An unset or empty `shell`
/// matches nothing, and neither does an empty command.
pub(super) fn is_the_users_shell(command: &str, shell: Option<&str>) -> bool {
    let Some(shell) = shell.filter(|shell| !shell.is_empty()) else {
        return false;
    };
    let command = command.trim_matches(' ');
    let bare = shell.rsplit('/').next().unwrap_or(shell);
    !command.is_empty() && (command == shell || command == bare)
}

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

#[cfg(test)]
mod tests {
    use super::is_the_users_shell;

    /// The owner's ruling of 2026-12-14 on #1848: with `$SHELL` `/bin/zsh`,
    /// `zsh` and `/bin/zsh`, spaces around them or not, are the person's
    /// shell; a shell with arguments, a second command, another shell, a
    /// path that differs or a part of the name are not.
    #[test]
    fn only_shell_or_its_bare_name_alone_is_the_users_shell() {
        let shell = Some("/bin/zsh");
        for command in ["zsh", "/bin/zsh", " zsh ", "  /bin/zsh"] {
            assert!(
                is_the_users_shell(command, shell),
                "{command:?} with $SHELL /bin/zsh was held"
            );
        }
        let held = [
            "zsh -l",
            "/bin/zsh -i",
            "bash",
            "/usr/local/bin/zsh",
            "bin/zsh",
            "zsh;ls",
            "zs",
            "z",
            "zshx",
            "sh",
            "",
            "   ",
        ];
        for command in held {
            assert!(
                !is_the_users_shell(command, shell),
                "{command:?} with $SHELL /bin/zsh started"
            );
        }
    }

    /// An unset or empty `$SHELL` matches nothing, an empty command included.
    #[test]
    fn no_shell_set_matches_nothing() {
        for shell in [None, Some("")] {
            for command in ["zsh", "/bin/zsh", "", " ", "sh"] {
                assert!(
                    !is_the_users_shell(command, shell),
                    "{command:?} with $SHELL {shell:?} started"
                );
            }
        }
    }

    /// A `$SHELL` with no directory is its own bare name; one ending in `/`
    /// has none, and an empty command still doesn't match it.
    #[test]
    fn a_shell_with_no_directory_or_a_trailing_slash() {
        assert!(is_the_users_shell("zsh", Some("zsh")));
        assert!(!is_the_users_shell("/bin/zsh", Some("zsh")));
        assert!(is_the_users_shell("/bin/zsh/", Some("/bin/zsh/")));
        assert!(!is_the_users_shell("", Some("/bin/zsh/")));
        assert!(!is_the_users_shell("zsh", Some("/bin/zsh/")));
    }
}
