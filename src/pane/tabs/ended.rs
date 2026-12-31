//! How a tab's program ended ([`TabEnd`]): a state of its own beside the tab's
//! name, never a part of it, and the one source of the words it is said in.
//! The divider draws its mark (`app::render::ended`).

use super::TabInfo;
use crate::pane::pty_host::{ProgramEnd, Verdict};

/// How a tab's program ended.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TabEnd {
    /// Its terminal closed with no exit seen: it may still run.
    Unseen,
    /// As its exit status says, or, for one in a jar, why there is none.
    Seen(ProgramEnd),
}

impl TabEnd {
    /// The end that a closed tab's exit `status` gives.
    pub fn of(status: Option<&portable_pty::ExitStatus>) -> Self {
        status.map_or(Self::Unseen, |status| Self::Seen(ProgramEnd::of(status)))
    }

    /// Whether it ended well or failed; unknown while it may run.
    pub const fn verdict(&self) -> Verdict {
        match self {
            Self::Unseen => Verdict::Unknown,
            Self::Seen(end) => end.verdict(),
        }
    }
}

/// In words: `exited 0`, `ended by signal 9`, or why nothing says how it ended.
impl std::fmt::Display for TabEnd {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unseen => f.write_str("may still run"),
            Self::Seen(ProgramEnd::Code(code)) => write!(f, "exited {code}"),
            Self::Seen(ProgramEnd::Signal(n)) => write!(f, "ended by signal {n}"),
            Self::Seen(ProgramEnd::NamedSignal(name)) => write!(f, "ended by signal {name}"),
            Self::Seen(end @ (ProgramEnd::Unknown | ProgramEnd::Lost(_))) => end.fmt(f),
        }
    }
}

impl TabInfo {
    /// How its program ended, in words. `None` for a tab that hasn't.
    pub fn end_words(&self) -> Option<String> {
        self.ended.as_ref().map(ToString::to_string)
    }

    /// Its label as shown, and how its program ended if it has:
    /// `cat (exited 0)`.
    pub fn shown_with_end(&self) -> String {
        let label = self.shown_label();
        match &self.ended {
            Some(end) => format!("{label} ({end})"),
            None => label,
        }
    }

    /// Whether its mark is that of a stopped program. An end's comes first.
    pub const fn shown_suspended(&self) -> bool {
        self.suspended && self.ended.is_none()
    }
}
