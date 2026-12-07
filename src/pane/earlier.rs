//! The program a tab had before a start in its place, and the one check
//! every start of a tab's program passes as it spawns (#1792, SPYC-TRAP
//! `jar-never-twice`): [`start_program`] spawns a program on a PTY of
//! spyc's or starts its jar, and first asks [`Earlier::shown_ended`] of the
//! program the tab had, as it is at that moment. What a restart read of the
//! tab's jar before, and the record it starts by, decide nothing here.
//!
//! A program has ended once its exit was seen, or once its exact process,
//! by pid and start (`proc_group::left_of_exactly`, as #1708 judges a saved
//! process), and what ran in its group, run no more. A tab that had a
//! program spyc can't name, its end unseen, starts nothing.

use super::jar::JarProcess;
use crate::state::sessions::SavedTab;

/// The program a tab had before a start in its place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Earlier {
    /// It had none: a new tab, a capture, an overlay, a tab that never
    /// started one, or a tab restored from a session file written before
    /// spyc saved what its tabs ran ([`Self::of_saved`]).
    None,
    /// Its exit was seen.
    Ended,
    /// It ran as `program`, its end unseen; `told` once a kill went to it,
    /// `jarred` when it ran in a jar.
    Ran {
        program: JarProcess,
        told: bool,
        jarred: bool,
    },
    /// It ran, as a process nothing names, its end unseen.
    Unknown { told: bool },
}

impl Earlier {
    /// Whether the program has ended, as it is now: [`Refused`] while what it
    /// left runs, or while nothing can tell.
    pub fn shown_ended(self) -> Result<(), Refused> {
        match self {
            Self::None | Self::Ended => Ok(()),
            Self::Ran {
                program,
                told,
                jarred,
            } => {
                let left =
                    crate::proc_group::left_of_exactly(program.pid, program.started, program.exact);
                if left.is_empty() {
                    Ok(())
                } else {
                    Err(Refused {
                        left: crate::proc_group::commands(&left),
                        told,
                        jarred,
                    })
                }
            }
            Self::Unknown { told } => Err(Refused {
                left: Vec::new(),
                told,
                jarred: true,
            }),
        }
    }

    /// What a restored tab had, as its save says. A tab from a file written
    /// before spyc saved what its tabs ran had none that spyc can look for:
    /// its program was a child of a spyc that has ended, and it starts as
    /// it did then.
    pub const fn of_saved(saved: &SavedTab) -> Self {
        match (saved.jar_program, &saved.jar_socket) {
            (Some(program), socket) => Self::Ran {
                program,
                told: false,
                jarred: socket.is_some(),
            },
            (None, Some(_)) => Self::Unknown { told: false },
            (None, None) => Self::None,
        }
    }
}

/// A start refused because the program its tab had may still run: what it
/// left that runs, each pid with its command (empty when nothing can tell),
/// whether a kill went to it, and whether it ran in a jar.
#[derive(Debug)]
pub struct Refused {
    pub left: Vec<(u32, Option<String>)>,
    pub told: bool,
    pub jarred: bool,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.left.is_empty() {
            f.write_str(
                "nothing was started: this tab's program's end wasn't seen, so nothing can \
                 tell whether it still runs",
            )
        } else {
            let pids: Vec<String> = self.left.iter().map(|(pid, _)| pid.to_string()).collect();
            write!(
                f,
                "nothing was started: what this tab's program left still runs (pid {})",
                pids.join(" ")
            )
        }
    }
}

impl std::error::Error for Refused {}

/// How a tab's program starts: on a PTY of spyc's, or in a jar that runs it.
pub enum How<'a> {
    Pty(PtyStart<'a>),
    Jar(JarStart<'a>),
}

/// A start on a PTY of spyc's: the PTY's slave, the program and its
/// arguments, where it starts, and its environment over spyc's.
pub struct PtyStart<'a> {
    pub slave: &'a std::os::fd::OwnedFd,
    pub argv: &'a [String],
    pub cwd: &'a std::path::Path,
    pub env: &'a [(String, String)],
}

/// A jar's start: its binary, the name `ps` shows, its arguments, its
/// standard input and environment.
pub struct JarStart<'a> {
    pub binary: &'a std::path::Path,
    pub arg0: String,
    pub args: Vec<String>,
    pub stdin: std::fs::File,
    pub env: &'a [(String, String)],
}

/// What [`start_program`] started.
pub enum Started {
    Pty(Box<dyn portable_pty::Child + Send + Sync>),
    Jar(spyc_jar::spawn::Child),
}

/// Start a tab's program as `how` says, once the program the tab had
/// before, `earlier`, has ended as it is now: the one place a tab's program
/// starts (`one_function_starts_a_tabs_program_and_checks_first`).
pub fn start_program(earlier: Earlier, how: How<'_>) -> anyhow::Result<Started> {
    earlier.shown_ended()?;
    match how {
        How::Pty(pty) => Ok(Started::Pty(Box::new(super::pty_host::native::spawn(
            pty.slave, pty.argv, pty.cwd, pty.env,
        )?))),
        How::Jar(jar) => {
            let cmd = jar.env.iter().fold(
                spyc_jar::spawn::Spawn::new(jar.binary)
                    .arg0(jar.arg0)
                    .args(jar.args)
                    .stdin(jar.stdin),
                |cmd, (k, v)| cmd.env(k, v),
            );
            // A test's jar ends once the test process has (`crate::test_jars`).
            #[cfg(test)]
            let cmd = cmd.env(crate::test_jars::LIFELINE, crate::test_jars::lifeline());
            Ok(Started::Jar(crate::fork_lock::forking(|| cmd.spawn())?))
        }
    }
}

impl super::Pane {
    /// A restart's kill of the program this tab runs on a PTY of spyc's,
    /// its exit seen within [`RESTART_REAP`] so the start in its place finds
    /// it ended (`earlier`); a program in a jar the restart's start ends
    /// there, and gets the kill alone.
    pub fn end_for_restart(&mut self) {
        self.try_kill();
        if self.host.jarred() || self.jar_socket().is_some() {
            return;
        }
        let until = std::time::Instant::now() + RESTART_REAP;
        while self.host.exit_status.is_none() && std::time::Instant::now() < until {
            match self.host.child.try_wait() {
                Ok(Some(status)) => self.host.exit_status = Some(status),
                Ok(None) => std::thread::sleep(std::time::Duration::from_millis(2)),
                Err(_) => break,
            }
        }
    }

    /// The program this tab had, as a start in its place looks for it, as
    /// the tab knows it now.
    pub fn earlier(&self) -> Earlier {
        let facts = self.host.jar_facts;
        let told = facts.told_to_end || self.restart_told_to_end().is_some();
        let lost = self
            .exit_status()
            .and_then(portable_pty::ExitStatus::signal)
            .and_then(|s| super::jar::Lost::ALL.into_iter().find(|l| l.label() == s));
        if self.exit_status().is_some() && lost.is_none() {
            return Earlier::Ended;
        }
        let jarred = self.host.jarred() || self.jar_socket().is_some() || lost.is_some();
        if let Some(program) = facts.program {
            return Earlier::Ran {
                program,
                told,
                jarred,
            };
        }
        match lost {
            // A stand-in for a start that ran nothing.
            Some(super::jar::Lost::Unstarted) if self.jar_socket().is_none() => Earlier::None,
            _ if jarred || self.starting => Earlier::Unknown { told },
            // A program on a PTY of spyc's, never reaped, is its child still:
            // its pid names no other process.
            _ => self
                .host
                .process_id()
                .and_then(super::jar::process_of)
                .map_or(Earlier::Ended, |program| Earlier::Ran {
                    program,
                    told,
                    jarred: false,
                }),
        }
    }
}
/// How long a restart waits for the program it killed on a PTY of spyc's
/// to exit: a `SIGKILL`ed process is gone at once, so only a process stuck
/// in the kernel outlasts it, and the start in its place then looks for it.
const RESTART_REAP: std::time::Duration = std::time::Duration::from_secs(1);

/// Whether `e` is a start [`start_program`] refused.
pub fn refused(e: &anyhow::Error) -> Option<&Refused> {
    e.downcast_ref::<Refused>()
}
