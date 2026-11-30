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
