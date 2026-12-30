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
                "{host} has no record of this tab's program, which ran before.\n\
                 The name may reach another machine now, or {host} has lost its files,\n\
                 so the program may still run where it was started."
            ),
            Self::Elsewhere => format!(
                "{host} isn't the machine this tab's program ran on,\n\
                 though it has the record of its start. The program may still run on the other."
            ),
            Self::Left(pid) => format!(
                "This tab's jar on {host} has gone, but not what it ran:\n\
                 pid {pid} still runs there, where no tab can reach it."
            ),
        };
        format!(
            "{why}\n\nNothing was started. ^a R asks before it starts another;\n^a x closes this tab."
        )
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
        format!("restart '{tab}'? {why}: y starts another copy beside it [y/N] ")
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
        "This tab's program on {host} had ended when this spyc came back for it,\nso it wasn't run \
         again. What it last showed and how it ended weren't kept.\n^a R runs it \
         again; ^a x closes this tab."
    )
}

/// What a tab says whose program ended before this spyc had it.
fn ended_before(host: &str) -> String {
    format!(
        "This tab's program on {host} ended before this spyc took the tab over, so it wasn't \
         started again.\n^a R starts it again; ^a x closes this tab."
    )
}

/// What a tab says whose program ended while spyc had no link to it.
fn ended_meanwhile(host: &str) -> String {
    format!(
        "This tab's program on {host} ended while there was no link to it, so it wasn't \
         started again.\n^a R starts it again; ^a x closes this tab."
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
pub const PROGRAM_NOT_TOLD: &str = "spyc: this tab's program wasn't started. spyc can't tell what its\n\
                                    command starts, or whether that is sent a prompt.\n\n\
                                    ^a R starts it, which sends any prompt again.\n";

/// What a tab says whose agent was given a prompt when it first ran.
const HAS_ITS_PROMPT: &str = "spyc: this tab's agent wasn't started again. Its command gives the\n\
                                  agent a prompt, or runs it once, and spyc knows no conversation\n\
                                  of an agent on another host to go back to.\n\n\
                                  ^a R starts it, which sends any prompt again.\n";
