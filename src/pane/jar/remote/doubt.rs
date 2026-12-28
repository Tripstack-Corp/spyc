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

/// What a tab says whose program ended before this spyc had it.
pub(super) fn ended_before(host: &str) -> String {
    format!(
        "This tab's program on {host} ended before this spyc took the tab over, so it wasn't \
         started again.\n^a R starts it again; ^a x closes this tab."
    )
}

/// What a tab says whose program ended while the link to its host stood still.
pub(super) fn ended_meanwhile(host: &str) -> String {
    format!(
        "This tab's program on {host} ended while the link to it stood still, so it wasn't \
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

/// The stand-in of size `size` that says [`held_for_its_prompt`].
pub(super) fn held(command: &str, size: (u16, u16)) -> crate::pane::jar::Jarred {
    let why = held_for_its_prompt(command);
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
