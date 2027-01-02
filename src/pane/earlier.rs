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
//! program spyc can't name, its end unseen, starts nothing. A start that goes
//! ahead makes the tab forget its program first ([`Forget`]): only the
//! start's welcome or its spawn's pid names the next one. One that refuses
//! started nothing, so the tab looks for the same program again (#1910), and
//! so did one that failed before it looked (#2494).
//!
//! Every state a tab can be in, and what each move does to it:
//! `docs/architecture/tab-states.md`.

use std::path::{Path, PathBuf};

use super::jar::JarProcess;
use crate::proc_group::Untied;
use crate::state::sessions::{SavedProgramState, SavedTab};

/// The program a tab had before a start in its place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Earlier {
    /// It had none: a new tab, a capture, an overlay, a tab that never
    /// started one, a tab restored from a session file written before spyc
    /// saved what its tabs ran, or a restore's fresh copy of a tab another
    /// spyc runs ([`Self::of_saved`]).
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
    /// It ran, as a process nothing names, its end unseen; `saved` when a
    /// restored tab's save named none, `jarred` when it ran in a jar, so a
    /// refusal never tells of a jar the tab never had (#2080).
    Unknown {
        told: bool,
        saved: bool,
        jarred: bool,
    },
    /// A start in its place is in flight: the program that start may have
    /// started has nothing naming it yet.
    Starting { told: bool },
}

impl Earlier {
    /// Whether a kill went to the program, its end unseen.
    pub const fn told(self) -> bool {
        matches!(
            self,
            Self::Ran { told: true, .. }
                | Self::Unknown { told: true, .. }
                | Self::Starting { told: true }
        )
    }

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
                        program: Some(program),
                        left: crate::proc_group::commands(left.named()),
                        anothers: left.named_is_anothers(),
                        untied: left.untied(),
                        told,
                        jarred,
                        saved: false,
                        starting: false,
                    })
                }
            }
            Self::Unknown {
                told,
                saved,
                jarred,
            } => Err(Refused {
                program: None,
                left: Vec::new(),
                anothers: false,
                untied: None,
                told,
                jarred,
                saved,
                starting: false,
            }),
            Self::Starting { told } => Err(Refused {
                program: None,
                left: Vec::new(),
                anothers: false,
                untied: None,
                told,
                jarred: true,
                saved: false,
                starting: true,
            }),
        }
    }

    /// What a restored tab had, as its save says (#1869). A save taken while
    /// a start was in flight names the tab's program only where that start had
    /// begun nothing yet (`Pane::saved_program`), and what it began since, its
    /// mark says (`state::sessions::started_since`); with none named, nothing
    /// can tell what runs. Only a file
    /// written before spyc saved what its tabs ran, naming neither a jar nor
    /// a program, has none that spyc can look for: its program was a child
    /// of a spyc that has ended, and it starts as it did then.
    pub const fn of_saved(saved: &SavedTab) -> Self {
        use crate::state::sessions::SavedProgramState as State;
        let told = matches!(saved.program_state, State::ToldToEnd | State::StartingTold);
        match (saved.program_state, saved.jar_program, &saved.jar_socket) {
            (State::Ended, ..) => Self::Ended,
            (State::Fresh, ..) | (State::WrittenBefore, None, None) => Self::None,
            (
                State::Running | State::ToldToEnd | State::Starting | State::StartingTold,
                None,
                _,
            ) => Self::Unknown {
                told,
                saved: true,
                jarred: saved.jar_socket.is_some(),
            },
            (_, Some(program), socket) => Self::Ran {
                program,
                told,
                jarred: socket.is_some(),
            },
            (State::WrittenBefore, None, Some(_)) => Self::Unknown {
                told: false,
                saved: false,
                jarred: true,
            },
        }
    }
}

/// A start refused because the program its tab had may still run: that
/// program, when it was looked for and something of it found, what it
/// left that runs, each pid with its command (empty when nothing can tell,
/// or when what runs can't be tied to the program, or no look could tell
/// whether anything does: `untied`, #2048),
/// whether another user runs any of that (`anothers`), whether a kill went to
/// it, whether it ran in a jar, whether a restored tab's save named none, and
/// whether a start in its place was in flight.
#[derive(Debug)]
pub struct Refused {
    pub program: Option<JarProcess>,
    pub left: Vec<(u32, Option<String>)>,
    pub anothers: bool,
    pub untied: Option<Untied>,
    pub told: bool,
    pub jarred: bool,
    pub saved: bool,
    pub starting: bool,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.untied == Some(Untied::Unsure) {
            f.write_str(
                "can't restart: spyc couldn't tell whether this tab's program still runs; ^a R \
                 looks again",
            )
        } else if self.untied.is_some() {
            f.write_str("can't restart: something from this tab's program may still be running")
        } else if self.left.is_empty() {
            f.write_str("can't restart: spyc didn't see this tab's program end")
        } else {
            let pids: Vec<String> = self.left.iter().map(|(pid, _)| pid.to_string()).collect();
            write!(
                f,
                "can't restart: this tab's program left pid {} running",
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

/// What a tab knows of the program a start in its place may have started:
/// once [`start_program`] has found the tab's own ended, it names none, and only the start's
/// welcome or its spawn's pid names one (#1792); a spawn the OS refused ran
/// nothing. The tab and the start share it, so a save taken meanwhile says it
/// too.
#[derive(Clone, Debug, Default)]
pub struct Forget(
    std::sync::Arc<(
        std::sync::atomic::AtomicU8,
        std::sync::OnceLock<PathBuf>,
        Named,
    )>,
);

/// What a start that failed once its jar ran left there, that jar told to end
/// (`jar::start_mark::Unfinished`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeftToEnd {
    pub jar: Option<JarProcess>,
    pub program: Option<JarProcess>,
}

/// The tab a [`Forget`] is of, for the mark its start leaves
/// (`jar::start_mark`, #2541).
#[derive(Debug, Default)]
struct Named {
    /// The tab's id.
    tab: std::sync::OnceLock<String>,
    /// The ids it had before its restarts, since a save last listed it.
    before: std::sync::Mutex<Vec<String>>,
    /// What the tab had before the start, which the start goes by.
    goes_by: std::sync::OnceLock<Earlier>,
    /// Set when the start takes the tab's program back or starts nothing.
    only_back: std::sync::OnceLock<()>,
    /// What the start left, for the tab's saves to name, and its jar's socket.
    left: std::sync::OnceLock<(LeftToEnd, PathBuf)>,
    /// For a restore's start, the program its save names, if any.
    restores: std::sync::OnceLock<Option<JarProcess>>,
    /// The start is a restart's, in the place of the tab with this id.
    restarts: std::sync::OnceLock<String>,
    /// The start hasn't looked yet whether another spyc runs the tab.
    looks: std::sync::atomic::AtomicBool,
    /// `^a R` was pressed while the start was in flight.
    restart: std::sync::atomic::AtomicBool,
}

/// A [`Forget`] once the tab has forgotten its program.
const FORGOT: u8 = 1;
/// A [`Forget`] once its start's spawn failed: no process was made.
const NOTHING_RAN: u8 = 2;
/// A [`Forget`] once its start saw the tab's program end.
const SAW_ITS_END: u8 = 3;
/// A [`Forget`] once its tab closed before the start forgot: it begins nothing.
const CLOSED: u8 = 4;

impl Forget {
    /// The tab forgets the program it had: it reads [`Earlier::Unknown`]
    /// until a program is named. Refused once the tab was [`Self::closed`].
    pub fn forget(&self) -> anyhow::Result<()> {
        let forgot = self.moves(|from| from != CLOSED, FORGOT);
        anyhow::ensure!(forgot, "the tab closed before its program started");
        Ok(())
    }

    /// The tab closed: a start that has begun nothing yet never does.
    ///
    /// SPYC-TRAP(jar-never-twice): one past its last look at whether the tab is
    /// wanted would begin beside the start of the same tab opened again, which
    /// goes by what this says was begun.
    pub fn closed(&self) {
        self.moves(|from| from == 0 || from == SAW_ITS_END, CLOSED);
    }

    /// Go `to` a state in one step where it may be left for that. Whether it did.
    fn moves(&self, may: impl Fn(u8) -> bool, to: u8) -> bool {
        use std::sync::atomic::Ordering::{AcqRel, Acquire};
        (self.0.0)
            .try_update(AcqRel, Acquire, |from| may(from).then_some(to))
            .is_ok()
    }

    /// The start's spawn failed, and the OS made no process (a failed spawn
    /// reaps the child it forked before it returns): nothing ran in the
    /// tab's place. Written only at the spawn's `Err` arm in
    /// [`start_program`], and by [`Self::never_asked`] (`only_a_welcome_or_a_spawns_pid_names_a_tabs_program`).
    fn nothing_ran(&self) {
        self.0
            .0
            .store(NOTHING_RAN, std::sync::atomic::Ordering::Release);
    }

    /// The start's jar has ended, and no owner had asked it for its program,
    /// which a jar holds until one does (`jar::start_mark`): nothing ran.
    /// Or that jar refused its first owner, unable to start the program, or its
    /// exit says that it started none (#2698).
    /// Written only once `jar::spawn` has reaped that jar
    /// (`only_a_welcome_or_a_spawns_pid_names_a_tabs_program`).
    pub(in crate::pane) fn never_asked(&self) {
        self.nothing_ran();
    }

    /// The start saw the program it replaces end, or found nothing of it left:
    /// one that then fails leaves nothing for the next to look for.
    pub fn saw_its_end(&self) {
        self.moves(|from| from == 0, SAW_ITS_END);
    }

    /// Whether the start neither saw the tab's program end nor found it
    /// ended: failed so, it leaves that program for the next to look for
    /// (#2494).
    #[must_use]
    pub fn untouched(&self) -> bool {
        self.0.0.load(std::sync::atomic::Ordering::Acquire) == 0
    }

    /// Whether a start in the tab's place has run, and nothing names what
    /// it started.
    #[must_use]
    pub fn forgot(&self) -> bool {
        self.0.0.load(std::sync::atomic::Ordering::Acquire) == FORGOT
    }

    /// Whether the start's spawn failed, or its jar ended unasked, so that
    /// nothing ran.
    #[must_use]
    pub fn ran_nothing(&self) -> bool {
        self.0.0.load(std::sync::atomic::Ordering::Acquire) == NOTHING_RAN
    }

    /// Whether the start saw the program it replaces end, and has begun
    /// nothing in its place.
    #[must_use]
    pub fn saw_end(&self) -> bool {
        self.0.0.load(std::sync::atomic::Ordering::Acquire) == SAW_ITS_END
    }

    /// The start is the tab `tab`'s.
    pub fn of_tab(&self, tab: &str) {
        let _ = self.0.2.tab.set(tab.to_string());
    }

    /// The tab's id, for a tab's start.
    #[must_use]
    pub fn tab(&self) -> Option<&str> {
        self.0.2.tab.get().map(String::as_str)
    }

    /// The tab had each of `ids` before: a session on disk may name it so.
    pub fn replacing(&self, ids: impl IntoIterator<Item = String>) {
        super::jar::start_mark::also(&mut self.before(), ids);
    }

    /// The ids the tab had before, those a session on disk may name it by.
    #[must_use]
    pub fn replaced(&self) -> Vec<String> {
        self.before().clone()
    }

    /// A save lists the tab by its own id: none before matters.
    pub fn listed(&self) {
        self.before().clear();
    }

    fn before(&self) -> std::sync::MutexGuard<'_, Vec<String>> {
        (self.0.2.before.lock()).unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The start goes by `earlier`, what the tab had before it.
    pub fn goes_by(&self, earlier: Earlier) {
        let _ = self.0.2.goes_by.set(earlier);
    }

    /// The start takes the tab's program back from its jar, or starts nothing.
    pub fn takes_back_only(&self) {
        let _ = self.0.2.only_back.set(());
    }

    /// Whether the start was only to take the tab's program back, and found it
    /// ended: that ran, so a save of the tab goes on naming it (#2788).
    #[must_use]
    pub fn took_back_in_vain(&self) -> bool {
        self.0.2.only_back.get().is_some() && self.saw_end()
    }

    /// Whether the start only takes back a tab whose save has its program ended and
    /// names it: a save made meanwhile says the same (#2788).
    #[must_use]
    pub fn takes_back_an_end(&self) -> bool {
        self.0.2.only_back.get().is_some()
            && self.restored().is_some()
            && self.still_goes_by() == Some(Earlier::Ended)
    }

    /// What the tab had, while its start has begun nothing in its place: what
    /// a save made meanwhile says of the tab.
    #[must_use]
    pub fn still_goes_by(&self) -> Option<Earlier> {
        (self.0.2.goes_by.get().copied()).filter(|_| !self.forgot() && !self.ran_nothing())
    }

    /// The start is a restore's, whose save names `program`.
    pub fn restores(&self, program: Option<JarProcess>) {
        let _ = self.0.2.restores.set(program);
    }

    /// The program that save names.
    fn restored(&self) -> Option<JarProcess> {
        self.0.2.restores.get().copied().flatten()
    }

    /// Whether the start is a restore's whose tab's program has ended: once
    /// that one's jar has gone the tab starts, or waits for `^a R` to start it,
    /// and a second start could only lose what is known of the first (#2680).
    #[must_use]
    pub fn follows_an_end(&self) -> bool {
        self.is_a_restores() && self.replaces_an_end()
    }

    /// Whether the start is a restore's.
    #[must_use]
    pub fn is_a_restores(&self) -> bool {
        self.0.2.restores.get().is_some()
    }

    /// Whether the start, a restore's or `^a R`'s, is of a tab whose program has
    /// ended: one in its place would know only that a start was in flight, and
    /// refuse for good (#2639). So of `^a R`'s on a tab that had run nothing, as
    /// one whose start failed. Never a retake's, which asks for no jar and starts
    /// nothing.
    #[must_use]
    pub fn replaces_an_end(&self) -> bool {
        self.0.1.get().is_some()
            && match self.0.2.goes_by.get() {
                Some(Earlier::Ended) => true,
                Some(Earlier::Ran { program, .. }) => !super::jar::program_runs(*program),
                Some(Earlier::None) => self.0.2.restarts.get().is_some(),
                _ => false,
            }
    }

    /// The start is a restart's, in the place of the tab `was`.
    pub fn restarts(&self, was: &str) {
        let _ = self.0.2.restarts.set(was.to_string());
    }

    /// The id the tab had before the restart this start is.
    #[must_use]
    pub fn restarted(&self) -> Option<&str> {
        self.0.2.restarts.get().map(String::as_str)
    }

    /// The start, a restart's, is to look (`yes`) whether another spyc runs the
    /// tab, or has: a mark of its own links the tab's two ids, or it failed.
    pub fn looks_elsewhere(&self, yes: bool) {
        (self.0.2.looks).store(yes, std::sync::atomic::Ordering::Release);
    }

    /// The id a save names the tab `id` by: the one it had before a restart that
    /// hasn't looked yet whether another spyc runs it.
    ///
    /// SPYC-TRAP(restart-looks-elsewhere): nothing else links the new id to that
    /// spyc's program. A save with it would let that spyc's next save take the mark
    /// that does, and the next `^a R` would start the tab beside it.
    #[must_use]
    pub fn saved_id<'a>(&'a self, id: &'a str) -> &'a str {
        (self.restarted())
            .filter(|_| (self.0.2.looks).load(std::sync::atomic::Ordering::Acquire))
            .unwrap_or(id)
    }

    /// Whether the tab had run nothing before the start.
    #[must_use]
    pub fn follows_nothing(&self) -> bool {
        self.0.2.goes_by.get() == Some(&Earlier::None)
    }

    /// Whether what that program left may still run, beside which nothing
    /// starts.
    #[must_use]
    pub fn follows_what_was_left(&self) -> bool {
        (self.0.2.goes_by.get()).is_some_and(|earlier| earlier.shown_ended().is_err())
    }

    /// `^a R` was pressed on the tab while the start was in flight.
    pub fn ask_restart(&self) {
        (self.0.2.restart).store(true, std::sync::atomic::Ordering::Release);
    }

    /// Whether that restart is still to be made: the start, now over, began
    /// nothing.
    #[must_use]
    pub fn owes_a_restart(&self) -> bool {
        self.0.2.restart.load(std::sync::atomic::Ordering::Acquire)
            && self.still_goes_by().is_some()
    }

    /// The start failed once its jar, at `socket`, ran, and `left` was told to
    /// end.
    pub fn leaves(&self, left: LeftToEnd, socket: PathBuf) {
        let _ = self.0.2.left.set((left, socket));
    }

    /// What it left so: what a save of the tab names, and the next start looks
    /// for.
    #[must_use]
    pub fn left_to_end(&self) -> Option<LeftToEnd> {
        (self.0.2.left.get().map(|(left, _)| *left)).filter(|_| self.forgot())
    }

    /// The jar it left so, where that is the one at `socket`: a restored tab's
    /// start has its jar where the one its save names was.
    #[must_use]
    pub fn left_jar_at(&self, socket: Option<&Path>) -> Option<JarProcess> {
        let (left, at) = self.0.2.left.get().filter(|_| self.forgot())?;
        left.jar.filter(|_| socket == Some(at.as_path()))
    }

    /// The jar it left so, where the program it ran is named, and that jar's
    /// socket: a tab whose start had no jar to ask first has it nowhere else.
    #[must_use]
    pub fn left_jar(&self) -> Option<(&Path, Option<JarProcess>)> {
        let (left, at) = self.0.2.left.get().filter(|_| self.forgot())?;
        left.program.map(|_| (at.as_path(), left.jar))
    }

    /// The start asks for the jar at `jar`, which the tab keeps once it
    /// has forgotten its program.
    pub fn asks(&self, jar: PathBuf) {
        let _ = self.0.1.set(jar);
    }

    /// The jar the start asked for, once it ran.
    #[must_use]
    pub fn kept_jar(&self) -> Option<&Path> {
        self.0
            .1
            .get()
            .map(PathBuf::as_path)
            .filter(|_| self.forgot())
    }
}

/// Start a tab's program as `how` says, once the program the tab had
/// before, `earlier`, has ended as it is now: the one place a tab's program
/// starts (`one_function_starts_a_tabs_program_and_checks_first`). The
/// earlier program is looked at, and one that may still run refuses the
/// start, the tab knowing what it did; then the tab forgets it (`forget`),
/// then the spawn: only its own error says nothing ran.
pub fn start_program(earlier: Earlier, forget: &Forget, how: How<'_>) -> anyhow::Result<Started> {
    earlier.shown_ended()?;
    forget.forget()?;
    let spawned = match how {
        How::Pty(pty) => super::pty_host::native::spawn(pty.slave, pty.argv, pty.cwd, pty.env)
            .map(|child| Started::Pty(Box::new(child))),
        // Under the state root, run through its held handle, and only this
        // user's own file no one else can write (`state::private::run_path`):
        // a refusal is `PermissionDenied`, and nothing ran.
        How::Jar(jar) => match crate::state::private::run_path(jar.binary) {
            Err(e) => Err(anyhow::Error::from(e)),
            Ok(binary) => {
                let cmd = jar.env.iter().fold(
                    spyc_jar::spawn::Spawn::new(&binary)
                        .arg0(jar.arg0)
                        .args(jar.args)
                        .stdin(jar.stdin),
                    |cmd, (k, v)| cmd.env(k, v),
                );
                // As a program on a PTY of spyc's gets (`native::spawn`).
                let cmd = if std::env::var_os("SHELL").is_none()
                    && !jar.env.iter().any(|(k, _)| k == "SHELL")
                {
                    cmd.env("SHELL", super::pty_host::native::users_shell())
                } else {
                    cmd
                };
                // A test's jar ends once the test process has (`crate::test_jars`).
                #[cfg(test)]
                let cmd = cmd.env(crate::test_jars::LIFELINE, crate::test_jars::lifeline());
                crate::fork_lock::forking(|| cmd.spawn())
                    .map(Started::Jar)
                    .map_err(anyhow::Error::from)
            }
        },
    };
    match spawned {
        Ok(started) => Ok(started),
        Err(e) => {
            forget.nothing_ran();
            Err(e)
        }
    }
}

/// A tab's program whose end was seen, and the variable its environment had
/// that no other tab's has (#1937).
#[derive(Debug, Clone)]
pub struct LastProgram {
    program: JarProcess,
    variable: (&'static str, std::ffi::OsString),
}

impl LastProgram {
    /// What it left running, each pid with its command, where its environment
    /// ties it to the program. Off the loop.
    pub fn left_running(&self) -> Vec<(u32, Option<String>)> {
        let (program, (name, value)) = (self.program, &self.variable);
        crate::proc_group::left_running(
            (program.pid, program.started, program.exact),
            (*name, value.as_os_str()),
        )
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

    /// What a save of this tab says of its program (#1869): one step with
    /// the jar fields saved beside it. A start in flight is saved as one,
    /// the program it replaces told to end or not, the start's own jar not
    /// yet confirmed. One that only takes the program back is no start: the
    /// program still has that tab, and a handover starts nothing in its place
    /// (SPYC-TRAP `handover-starts-no-ended-tab`). One whose end its save saw had
    /// ended before, and is saved so still (#2788).
    pub fn program_state(&self) -> SavedProgramState {
        let earlier = self.earlier();
        let told = earlier.told();
        let only_back = self.host.forget.0.2.only_back.get().is_some();
        let had_ended = || self.host.forget.takes_back_an_end();
        match earlier {
            Earlier::Starting { .. } if had_ended() => SavedProgramState::Ended,
            Earlier::Starting { .. } if only_back && told => SavedProgramState::ToldToEnd,
            Earlier::Starting { .. } if only_back => SavedProgramState::Running,
            Earlier::Starting { .. } if told => SavedProgramState::StartingTold,
            Earlier::Starting { .. } => SavedProgramState::Starting,
            Earlier::None | Earlier::Ended => SavedProgramState::Ended,
            _ if told => SavedProgramState::ToldToEnd,
            Earlier::Ran { .. } | Earlier::Unknown { .. } => SavedProgramState::Running,
        }
    }

    /// The program a save of this tab names, for a restore to look for: the
    /// one it runs, the one a failed start left told to end, or, while a start
    /// that has begun nothing yet is in flight, the one that start goes by
    /// (#2585, #2594), or whose end the save it restores saw (#2680). One that
    /// was only to take that back, and failed, leaves it named.
    pub fn saved_program(&self) -> Option<JarProcess> {
        let forget = &self.host.forget;
        if !self.starting {
            let left = || forget.left_to_end()?.program;
            let named = self.host.jar_facts().looks_for().or_else(left);
            if named.is_some() || !forget.took_back_in_vain() {
                return named;
            }
        }
        match forget.still_goes_by()? {
            Earlier::Ran { program, .. } => Some(program),
            Earlier::Ended => forget.restored(),
            _ => None,
        }
    }

    /// The program this tab, `id`, had, once its end was seen; `None` while it
    /// may run, or where nothing names it.
    pub fn last_program(&self, id: &str) -> Option<LastProgram> {
        if self.earlier() != Earlier::Ended {
            return None;
        }
        let variable = match self.jar_socket() {
            Some(socket) => ("SPYC_JAR_SOCKET", socket.as_os_str().to_owned()),
            None => ("SPYC_PANE_ID", id.into()),
        };
        Some(LastProgram {
            program: self.host.jar_facts().program()?,
            variable,
        })
    }

    /// The program this tab had, as a start in its place looks for it, as
    /// the tab knows it now.
    pub fn earlier(&self) -> Earlier {
        let facts = self.host.jar_facts();
        let told = facts.told_to_end || self.restart_told_to_end().is_some();
        // What the start in flight started, if anything, nothing names yet;
        // the program it replaces is the start's own to look for.
        if self.starting {
            return Earlier::Starting { told };
        }
        let lost = self
            .exit_status()
            .and_then(portable_pty::ExitStatus::signal)
            .and_then(|s| super::jar::Lost::ALL.into_iter().find(|l| l.label() == s));
        if self.exit_status().is_some() && lost.is_none() {
            return Earlier::Ended;
        }
        let jarred = self.host.jarred() || self.jar_socket().is_some() || lost.is_some();
        let unknown = Earlier::Unknown {
            told,
            saved: false,
            jarred,
        };
        if let Some(program) = facts.program() {
            return Earlier::Ran {
                program,
                told,
                jarred,
            };
        }
        // A start ran in the tab's place, and what it started is named only
        // where it failed once its jar's welcome had, and told that to end.
        if self.host.forget.forgot() {
            let left = self.host.forget.left_to_end();
            return left
                .and_then(|left| left.program)
                .map_or(unknown, |program| Earlier::Ran {
                    program,
                    told,
                    jarred: true,
                });
        }
        // A start whose spawn the OS refused ran nothing in the tab's place,
        // its earlier program shown ended first.
        if self.host.forget.ran_nothing() {
            return Earlier::None;
        }
        // One that saw its earlier program end and then failed began nothing.
        if self.host.forget.saw_end() {
            return Earlier::Ended;
        }
        // A start refused beside this program, which it found running, or
        // what it left (#1910), or one that failed before it looked (#2494):
        // nothing has started in the tab's place since.
        if let Some(program) = facts.looks_for() {
            return Earlier::Ran {
                program,
                told,
                jarred: self.jar_socket().is_some(),
            };
        }
        // A start that failed before it looked, nothing naming the program it
        // had to look for (#2494).
        if let Some(unnamed) = facts.unnamed(self.jar_socket().is_some()) {
            return unnamed;
        }
        match lost {
            // A stand-in for a start that ran nothing.
            Some(super::jar::Lost::Unstarted) if self.jar_socket().is_none() => Earlier::None,
            _ if jarred => unknown,
            // A program on a PTY of spyc's, never reaped, is its child still:
            // its pid names no other process. A pane with no pid and no exit
            // seen (a stand-in not yet ended) names nothing.
            _ => self.host.process_id().map_or(unknown, |pid| {
                let read = crate::proc_group::read_of(pid);
                match read.start {
                    crate::proc_group::Start::Gone => Earlier::Ended,
                    // Still there, as nothing reaped it (#2080).
                    crate::proc_group::Start::Unreadable => unknown,
                    crate::proc_group::Start::At(started) => Earlier::Ran {
                        program: JarProcess {
                            pid,
                            started,
                            exact: read.exact,
                        },
                        told,
                        jarred: false,
                    },
                }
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

#[cfg(test)]
#[path = "earlier_guard_tests.rs"]
mod guard_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::sessions::SavedProgramState as State;

    const PROGRAM: JarProcess = JarProcess {
        pid: 7,
        started: 9,
        exact: crate::proc_group::Exact::NONE,
    };

    fn saved(state: State, program: Option<JarProcess>, socket: bool) -> SavedTab {
        let mut tab: SavedTab = serde_json::from_value(serde_json::json!({
            "command": "sh", "label": "sh", "cwd": "/tmp"
        }))
        .unwrap();
        tab.program_state = state;
        tab.jar_program = program;
        tab.jar_socket = socket.then(|| "/tmp/j.sock".into());
        tab
    }

    /// A start refused beside the program the tab had started nothing, so the
    /// tab still looks for that program (#1910); one that finds it ended
    /// forgets it before its spawn, whose failure alone says nothing ran.
    #[test]
    fn only_a_start_that_goes_ahead_forgets_the_tabs_program() {
        let slave: std::os::fd::OwnedFd = std::fs::File::open("/dev/null").unwrap().into();
        let start = |earlier, forget: &Forget| {
            let how = How::Pty(PtyStart {
                slave: &slave,
                argv: &["/nonexistent/program".to_string()],
                cwd: std::path::Path::new("/"),
                env: &[],
            });
            start_program(earlier, forget, how).err()
        };
        let refusing = Forget::default();
        let program = crate::pane::jar::process_of(std::process::id()).unwrap();
        for earlier in [
            Earlier::Unknown {
                told: false,
                saved: true,
                jarred: true,
            },
            Earlier::Starting { told: false },
        ] {
            let e = start(earlier, &refusing).expect("nothing vouches for it");
            assert!(refused(&e).is_some(), "{e:#}");
            assert!(!refusing.forgot() && !refusing.ran_nothing());
        }
        let gone = Earlier::Ran {
            program: JarProcess {
                started: 1,
                exact: crate::proc_group::Exact::NONE,
                ..program
            },
            told: false,
            jarred: true,
        };
        let going = Forget::default();
        let e = start(gone, &going).expect("no such program");
        assert!(refused(&e).is_none(), "{e:#}");
        assert!(going.ran_nothing(), "{e:#}");
    }

    /// A failed start's jar is the restored tab's only where it has the socket
    /// the tab asked first (#2050): the jar at another is no answer to that ask.
    #[test]
    fn a_failed_starts_jar_is_named_only_at_the_socket_asked_first() {
        let start = Forget::default();
        let left = LeftToEnd {
            jar: Some(PROGRAM),
            program: None,
        };
        start.leaves(left, "/tmp/j.sock".into());
        start.forget().unwrap();
        let at = |socket| start.left_jar_at(socket);
        assert_eq!(at(Some(Path::new("/tmp/j.sock"))), Some(PROGRAM));
        assert_eq!(at(Some(Path::new("/tmp/other.sock"))), None);
        assert_eq!(at(None), None);
    }

    /// What a restore looks for, as its save says (#1869): only a file written
    /// before saves said it, naming nothing, has nothing to look for, and a
    /// save taken mid-start names a program only while that start had begun
    /// nothing.
    #[test]
    fn a_restore_looks_for_what_its_save_names() {
        let unknown = |told, jarred| Earlier::Unknown {
            told,
            saved: true,
            jarred,
        };
        let ran = |told, jarred| Earlier::Ran {
            program: PROGRAM,
            told,
            jarred,
        };
        let before = Earlier::Unknown {
            told: false,
            saved: false,
            jarred: true,
        };
        for (state, program, socket, earlier) in [
            (State::WrittenBefore, None, false, Earlier::None),
            (State::WrittenBefore, None, true, before),
            (State::WrittenBefore, Some(PROGRAM), true, ran(false, true)),
            (State::Running, None, false, unknown(false, false)),
            (State::Running, None, true, unknown(false, true)),
            (State::Running, Some(PROGRAM), false, ran(false, false)),
            (State::ToldToEnd, Some(PROGRAM), true, ran(true, true)),
            (State::ToldToEnd, None, true, unknown(true, true)),
            (State::Ended, Some(PROGRAM), true, Earlier::Ended),
            (State::Starting, Some(PROGRAM), true, ran(false, true)),
            (State::StartingTold, Some(PROGRAM), true, ran(true, true)),
            (State::Starting, None, true, unknown(false, true)),
            (State::StartingTold, None, true, unknown(true, true)),
            (State::Fresh, None, false, Earlier::None),
        ] {
            let tab = saved(state, program, socket);
            assert_eq!(
                Earlier::of_saved(&tab),
                earlier,
                "{state:?} {program:?} {socket}"
            );
        }
    }

    /// #2080: a program on a PTY of spyc's, its exit not seen and its start
    /// unreadable, is its child still: it hasn't ended, whatever the tab
    /// remembers of its start, so nothing starts in its place and a save
    /// says it runs. Once its exit is seen, it has.
    #[test]
    fn a_program_whose_start_cant_be_read_hasnt_ended_until_its_exit_is_seen() {
        let dir = tempfile::tempdir().unwrap();
        crate::proc_group::READ_FAILS.set(Some(rustix::io::Errno::AGAIN.raw_os_error()));
        let mut pane = crate::pane::Pane::spawn_with_env(
            "cat",
            24,
            80,
            dir.path(),
            &dir.path().join("context"),
            &[],
            std::sync::Arc::new(|| {}),
        )
        .unwrap();
        let mut seen = Vec::new();
        for forgot in [true, false] {
            if !forgot {
                pane.host.forget = Forget::default();
            }
            assert_eq!(pane.host.forget.forgot(), forgot, "premise");
            let refused = pane.earlier().shown_ended();
            seen.push((forgot, refused.map_err(|r| r.jarred), pane.program_state()));
        }
        pane.end_for_restart();
        let ended = pane.earlier();
        crate::proc_group::READ_FAILS.set(None);
        assert_eq!(
            seen,
            [
                (true, Err(false), State::Running),
                (false, Err(false), State::Running)
            ],
            "(the start remembered, whether a start in its place may go ahead or is refused \
             beside a jar, what a save says)"
        );
        assert_eq!(ended, Earlier::Ended, "its exit was seen");
    }

    /// A tab's program that runs as another user, as one behind `sudo` does,
    /// hasn't ended: nothing starts in its place, and a restore's start doesn't
    /// follow its end. Once a later process has its pid, both do.
    #[test]
    fn a_program_that_runs_as_another_user_hasnt_ended() {
        use crate::proc_group::other_user_tests::{earlier_program_of_its_pid, others_program};
        let (Some(runs), Some(gone)) = (others_program(), earlier_program_of_its_pid()) else {
            return;
        };
        let look = |program| {
            let earlier = Earlier::Ran {
                program,
                told: false,
                jarred: true,
            };
            let start = Forget::default();
            start.goes_by(earlier);
            start.restores(Some(program));
            start.asks("/tmp/j.sock".into());
            (earlier.shown_ended().is_ok(), start.follows_an_end())
        };
        assert_eq!(look(runs), (false, false), "it runs");
        assert_eq!(look(gone), (true, true), "its pid is another's");
    }
}
