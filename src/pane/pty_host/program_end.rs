//! How a reaped program ended, as a capture or a background task shows it:
//! the code it exited with, the signal that ended it, or, for a program in a
//! jar, why there's no exit to show: `signal N`, `exit unknown`, `jar lost`.
//! A tab says the same end in its own words (`tabs::TabEnd`).

use crate::pane::jar::{EXIT_UNKNOWN, Lost};

/// How a reaped program ended.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ProgramEnd {
    /// It exited with this code.
    Code(u32),
    /// The signal with this number ended it.
    Signal(i32),
    /// A signal ended it, known only by the name the system gives it: a
    /// program run without a jar, on Linux.
    NamedSignal(String),
    /// Its jar couldn't learn how it ended.
    Unknown,
    /// Its jar went, let it go, or never started it: there's no exit.
    Lost(Lost),
}

/// What an end says of the program's run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// It exited 0.
    Succeeded,
    /// A non-zero code or a signal.
    Failed,
    /// No exit to judge by: never a number, never success.
    Unknown,
}

impl ProgramEnd {
    /// The end `status` gives. A jar's host carries a signal as `signal N`
    /// and an end with no exit as a [`Lost`] label or [`EXIT_UNKNOWN`], each
    /// in the signal's place, where `exit_code()` reads 1.
    pub fn of(status: &portable_pty::ExitStatus) -> Self {
        let Some(signal) = status.signal() else {
            return Self::Code(status.exit_code());
        };
        if let Some(lost) = Lost::ALL.into_iter().find(|l| signal == l.label()) {
            Self::Lost(lost)
        } else if signal == EXIT_UNKNOWN {
            Self::Unknown
        } else {
            crate::pane::tabs::signal_number(signal)
                .map_or_else(|| Self::NamedSignal(signal.to_string()), Self::Signal)
        }
    }

    pub const fn verdict(&self) -> Verdict {
        match self {
            Self::Code(0) => Verdict::Succeeded,
            Self::Code(_) | Self::Signal(_) | Self::NamedSignal(_) => Verdict::Failed,
            Self::Unknown | Self::Lost(_) => Verdict::Unknown,
        }
    }

    /// Its verdict's glyph.
    pub const fn glyph(&self) -> &'static str {
        self.verdict().glyph()
    }
}

impl Verdict {
    /// `✓` for success, `✗` for a failure, `?` with no exit to judge by.
    pub const fn glyph(self) -> &'static str {
        match self {
            Self::Succeeded => "\u{2713}",
            Self::Failed => "\u{2717}",
            Self::Unknown => "?",
        }
    }
}

impl std::fmt::Display for ProgramEnd {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Code(code) => write!(f, "exit {code}"),
            Self::Signal(n) => write!(f, "signal {n}"),
            Self::NamedSignal(name) => f.write_str(name),
            Self::Unknown => f.write_str(EXIT_UNKNOWN),
            Self::Lost(lost) => f.write_str(lost.label()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ProgramEnd, Verdict};
    use crate::pane::jar::{EXIT_UNKNOWN, Lost};
    use portable_pty::ExitStatus;

    fn end(status: &ExitStatus) -> (ProgramEnd, String, &'static str, Verdict) {
        let end = ProgramEnd::of(status);
        let text = end.to_string();
        let (glyph, verdict) = (end.glyph(), end.verdict());
        (end, text, glyph, verdict)
    }

    #[test]
    fn a_code_reads_as_its_code_and_only_0_succeeds() {
        assert_eq!(
            end(&ExitStatus::with_exit_code(0)),
            (
                ProgramEnd::Code(0),
                "exit 0".into(),
                "\u{2713}",
                Verdict::Succeeded
            )
        );
        assert_eq!(
            end(&ExitStatus::with_exit_code(3)),
            (
                ProgramEnd::Code(3),
                "exit 3".into(),
                "\u{2717}",
                Verdict::Failed
            )
        );
    }

    /// The jar's `signal N`, and a jarless program's name for it with its
    /// number (macOS) or without (Linux): a failure, never a code.
    #[test]
    fn a_signal_reads_as_its_signal() {
        for (given, text) in [
            ("signal 9", "signal 9"),
            ("Killed: 9", "signal 9"),
            ("Killed", "Killed"),
        ] {
            let (_, shown, glyph, verdict) = end(&ExitStatus::with_signal(given));
            assert_eq!(
                (shown.as_str(), glyph, verdict),
                (text, "\u{2717}", Verdict::Failed),
                "{given}"
            );
        }
    }

    /// An exit the jar couldn't learn, and each way a jar leaves no exit,
    /// read as themselves: the third state, never a number or success.
    #[test]
    fn an_end_with_no_exit_reads_as_itself() {
        assert_eq!(
            end(&ExitStatus::with_signal(EXIT_UNKNOWN)),
            (
                ProgramEnd::Unknown,
                "exit unknown".into(),
                "?",
                Verdict::Unknown
            )
        );
        for lost in Lost::ALL {
            assert_eq!(
                end(&ExitStatus::with_signal(lost.label())),
                (
                    ProgramEnd::Lost(lost),
                    lost.label().into(),
                    "?",
                    Verdict::Unknown
                )
            );
        }
    }
}
