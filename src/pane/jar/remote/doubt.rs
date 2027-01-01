//! Why a remote tab's program may still run where nobody can reach it, and what
//! spyc says of it. Nothing is started in its place until the user says so to
//! that very doubt (SPYC-TRAP `remote-gone-on-evidence`): the tab stays, its
//! save still names the program, and `^a R` asks.

/// What keeps spyc from saying that a tab's last program has gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Doubt {
    /// Its host has no record of a start that was heard to run, or that was
    /// sent to another machine or boot of that name.
    NoRecord,
    /// The record there is another machine's, whose processes this one can't
    /// see.
    Elsewhere,
    /// Its jar has gone, and what it ran still runs there, this pid of it.
    Left(u32),
}

impl Doubt {
    /// Whether `other` is the same doubt, for a yes to one to answer it.
    pub(super) fn same(self, other: Self) -> bool {
        std::mem::discriminant(&self) == std::mem::discriminant(&other)
    }

    /// What the tab's screen says, its host being `host`.
    pub(super) fn screen(self, host: &str) -> String {
        let why = match self {
            Self::NoRecord => format!(
                "{host} has no record of this tab's program.\nIt may be another machine now, or \
                 its files were deleted.\nThe program may still run where it was started."
            ),
            Self::Elsewhere => format!(
                "{host} isn't the machine this tab's program ran on.\nThe program may still run \
                 on the other one."
            ),
            Self::Left(pid) => format!(
                "This tab's jar on {host} has gone, but left pid {pid} running,\nand no tab can \
                 reach it."
            ),
        };
        format!("{why}\n\n^a R asks, then starts another; ^a x closes this tab.")
    }

    /// The question `^a R` asks of the tab `label` on `host`.
    pub fn question(self, label: &str, host: &str) -> String {
        let why = match self {
            Self::NoRecord => {
                format!("{host} has no record of its program, which may still run elsewhere")
            }
            Self::Elsewhere => {
                format!("{host} isn't the machine it ran on, where it may still run")
            }
            Self::Left(pid) => format!("what it ran on {host} still runs there, pid {pid}"),
        };
        let tab = spyc_jar::clean::shown_name(label);
        format!("'{tab}': {why}. Start another copy beside it? [y/N] ")
    }

    /// Why a tab that closed may leave a program running, after its host.
    pub(super) fn unended(self) -> String {
        match self {
            Self::NoRecord => "it has no record of it".into(),
            Self::Elsewhere => "it isn't the machine it ran on".into(),
            Self::Left(pid) => format!("its jar has gone, and pid {pid} still runs there"),
        }
    }
}

impl super::FarStart<'_> {
    /// The stand-in for a tab whose program isn't started once it has gone;
    /// `ran` when it is known to have run.
    pub(super) fn instead_of_starting(&self, ran: bool) -> Option<crate::pane::jar::Jarred> {
        use super::Why;
        let host = &self.tab.host;
        let why = match self.reason {
            Why::TakenOver if ran => ended_before(host),
            Why::Found => ended_before(host),
            Why::LeftEnded if ran => ended_away(host),
            Why::Back => ended_meanwhile(host),
            Why::OnlyBack => return Some(held(held_for_its_prompt(self.command), self.size)),
            _ => return None,
        };
        Some(crate::pane::jar::ended_unknown(&why, self.size))
    }
}

/// What a restored tab says whose command had ended before spyc came back (#2788).
fn ended_away(host: &str) -> String {
    format!(
        "This tab's program on {host} has ended. Its output and exit status weren't kept.\n^a R \
         runs it again; ^a x closes this tab."
    )
}

/// What a tab says whose program ended before this spyc had it.
fn ended_before(host: &str) -> String {
    format!("This tab's program on {host} has ended.\n^a R starts it again; ^a x closes this tab.")
}

/// What a tab says whose program ended while spyc had no link to it.
fn ended_meanwhile(host: &str) -> String {
    format!(
        "This tab's program on {host} ended while disconnected.\n^a R starts it again; ^a x \
         closes this tab."
    )
}

/// What a tab on another host, held for the prompt `command` may give, says.
pub fn held_for_its_prompt(command: &str) -> &'static str {
    if crate::agent::behind_a_shell::cant_tell_what_it_starts(command) {
        PROGRAM_NOT_TOLD
    } else {
        HAS_ITS_PROMPT
    }
}

/// A stand-in that says `why`, text of spyc's own, for a tab left unstarted.
fn held(why: &'static str, size: (u16, u16)) -> crate::pane::jar::Jarred {
    crate::pane::jar::ended(why, crate::pane::jar::Lost::Unstarted, size)
}

/// What a tab says, here or on another host, that is held since its command may
/// give a prompt to a program spyc doesn't know
/// ([`crate::agent::behind_a_shell::cant_tell_what_it_starts`]).
pub const PROGRAM_NOT_TOLD: &str = "spyc: this tab wasn't started, as that might send a prompt \
                                    again.\n\n^a R starts it anyway.\n";

/// What a tab says whose agent was given a prompt when it first ran.
const HAS_ITS_PROMPT: &str = "spyc: this tab's agent wasn't started: spyc doesn't know \
                              its\nconversation, and starting it may send its prompt again.\n\n^a \
                              R starts it anyway.\n";
