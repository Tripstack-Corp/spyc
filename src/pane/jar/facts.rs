//! What a tab knows of its jar as a process, and of the program the jar or
//! a PTY of spyc's runs (#1792, the owner's option 1). The program field is
//! private: only a welcome ([`JarFacts::welcomed`]) or a native spawn's pid
//! ([`JarFacts::spawned`]) names one, so nothing copies another tab's, or a
//! record's, into a tab (`only_a_welcome_or_a_spawns_pid_names_a_tabs_program`).
//! The program a start was refused beside is kept apart from it (#1910): the
//! next start looks for it, and nothing says the tab runs it.

use super::{JarProcess, Jarred};

/// What a pane knows of its jar as a process (R4-1): which it is, and
/// whether the tab is detached because it runs but couldn't be reached, so
/// `^a R` takes it back once it can be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JarFacts {
    pub process: Option<JarProcess>,
    pub unreached: bool,
    /// The program the tab runs, as a process: what a start in its place
    /// looks for (`crate::pane::earlier`).
    program: Option<JarProcess>,
    /// The program an earlier start in this tab's place left it with.
    kept: Kept,
    /// A restart told the program to end, and its end wasn't seen (#1792).
    pub told_to_end: bool,
}

/// The program a start that failed left its tab with, which the tab doesn't
/// run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kept {
    None,
    /// The start was refused beside it, found running, or what it left, as
    /// the start refused (#1910): the next start looks for it.
    Beside(JarProcess),
    /// A restart was to end it first and never saw it end (#2025): kept only
    /// to name what of it still runs. Its jar ran on without this spyc, so
    /// another may have replaced it: no start goes by it, and no save says it.
    Unended(JarProcess),
}

impl JarFacts {
    /// Nothing known.
    pub const NONE: Self = Self {
        process: None,
        unreached: false,
        program: None,
        kept: Kept::None,
        told_to_end: false,
    };

    /// What `j`'s stand-ins say of its jar, with the program its welcome
    /// named (`connect`, and a take-back carrying it), or none.
    pub(in crate::pane) const fn welcomed(j: &Jarred) -> Self {
        Self {
            process: j.process,
            unreached: j.unreached,
            program: j.program,
            kept: Kept::None,
            told_to_end: false,
        }
    }

    /// A program spyc spawned on a PTY of its own, named by the pid its
    /// spawn returned.
    pub(in crate::pane) fn spawned(pid: Option<u32>) -> Self {
        Self {
            program: pid.and_then(super::process_of),
            ..Self::NONE
        }
    }

    /// The program the tab runs, as its welcome or its spawn's pid named it.
    pub const fn program(&self) -> Option<JarProcess> {
        self.program
    }

    /// The program a start in the tab's place looks for: the one it runs, or
    /// the one an earlier start was refused beside (#1910).
    pub const fn looks_for(&self) -> Option<JarProcess> {
        match (self.program, self.kept) {
            (Some(program), _) | (None, Kept::Beside(program)) => Some(program),
            (None, Kept::None | Kept::Unended(_)) => None,
        }
    }

    /// The program a restart never saw end, to name and never to start by.
    pub const fn unended(&self) -> Option<JarProcess> {
        match self.kept {
            Kept::Unended(program) => Some(program),
            Kept::None | Kept::Beside(_) => None,
        }
    }

    /// A restart of the tab never saw `program` end.
    pub(in crate::pane) const fn left_unended(&mut self, program: JarProcess) {
        self.kept = Kept::Unended(program);
    }

    /// A start in the tab's place was refused beside `program`.
    pub(in crate::pane) const fn keep_looking_for(&mut self, program: JarProcess) {
        self.kept = Kept::Beside(program);
    }
}
