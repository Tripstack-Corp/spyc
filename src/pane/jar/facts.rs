//! What a tab knows of its jar as a process, and of the program the jar or
//! a PTY of spyc's runs (#1792, the owner's option 1). The program field is
//! private: only a welcome ([`JarFacts::welcomed`]) or a native spawn's pid
//! ([`JarFacts::spawned`]) names one, so nothing copies another tab's, or a
//! record's, into a tab (`only_a_welcome_or_a_spawns_pid_names_a_tabs_program`).
//! The program a start was refused beside is kept apart from it (#1910): the
//! next start looks for it, and nothing says the tab runs it. So is what a
//! start that failed before it looked had to look for (#2494).

use super::{JarProcess, Jarred};
use crate::pane::earlier::Earlier;

/// Why nothing names the program a start that failed before it looked had to
/// look for (#2494).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unnamed {
    /// The tab's save named none.
    Saved,
    /// The tab knew of one, and nothing named it.
    Unknown,
    /// The tab was still starting.
    Starting,
}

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
    /// The program a start in this tab's place was refused beside, found
    /// running, or what it left, as the start refused (#1910), or failed
    /// before it looked for (#2494).
    refused_beside: Option<JarProcess>,
    /// What a start that failed before it looked had to look for, where
    /// nothing names it: the next start refuses, as that one would have.
    unnamed: Option<Unnamed>,
    /// A restart told the program to end, and its end wasn't seen (#1792).
    pub told_to_end: bool,
}

impl JarFacts {
    /// Nothing known.
    pub const NONE: Self = Self {
        process: None,
        unreached: false,
        program: None,
        refused_beside: None,
        unnamed: None,
        told_to_end: false,
    };

    /// What `j`'s stand-ins say of its jar, with the program its welcome
    /// named (`connect`, and a take-back carrying it), or none.
    pub(in crate::pane) const fn welcomed(j: &Jarred) -> Self {
        Self {
            process: j.process,
            unreached: j.unreached,
            program: j.program,
            refused_beside: None,
            unnamed: None,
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
    /// the one an earlier start was refused beside (#1910) or never got to
    /// look for (#2494).
    pub const fn looks_for(&self) -> Option<JarProcess> {
        match self.program {
            Some(program) => Some(program),
            None => self.refused_beside,
        }
    }

    /// A start in the tab's place was refused beside `program`.
    pub(in crate::pane) const fn keep_looking_for(&mut self, program: JarProcess) {
        self.refused_beside = Some(program);
    }

    /// What the tab had, where a start failed before it looked and nothing
    /// names it.
    pub const fn unnamed(&self) -> Option<Earlier> {
        let told = self.told_to_end;
        match self.unnamed {
            None => None,
            Some(Unnamed::Saved) => Some(Earlier::Unknown { told, saved: true }),
            Some(Unnamed::Unknown) => Some(Earlier::Unknown { told, saved: false }),
            Some(Unnamed::Starting) => Some(Earlier::Starting { told }),
        }
    }

    /// A start in the tab's place failed before it looked for `earlier`.
    pub(in crate::pane) const fn keep_earlier(&mut self, earlier: Earlier) {
        match earlier {
            Earlier::None | Earlier::Ended => {}
            Earlier::Ran { program, .. } => self.keep_looking_for(program),
            Earlier::Unknown { saved: true, .. } => self.unnamed = Some(Unnamed::Saved),
            Earlier::Unknown { saved: false, .. } => self.unnamed = Some(Unnamed::Unknown),
            Earlier::Starting { .. } => self.unnamed = Some(Unnamed::Starting),
        }
    }
}
