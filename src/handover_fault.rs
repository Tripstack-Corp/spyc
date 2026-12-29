//! A debug build's crash at a named point of a handover (#1451).
//! `SPYC_HANDOVER_FAULT=<point>` makes spyc end itself with `SIGKILL` the
//! first time it reaches `<point>`, and `<point>:<n>` the `n`th time, as a
//! crash or a `kill -9` would: no destructor, no save, no word to a jar. It
//! says which point on its standard error first, so a test can tell the point
//! from any other death. A release build reads no variable and its points do
//! nothing, as `SPYC_JAR_RESUME_FAULT` is for the jar's resume.
//!
//! A point follows each durable write and each release of a jar in the four
//! handovers, `^d`, `:upgrade`, `:detach project` and `:attach project`,
//! and in `:detach tab` and `:attach tab`, which share their code. The
//! writes are the session's files (its manifest, its jar's token, the jar
//! itself started); a release ends this spyc's connection to a jar. The guard
//! below knows them by what they reach (#1423): it reads every function in
//! `src/`, takes a write to be a change to a file where the sessions, tokens
//! and session jars are kept, the session jar's start or a jar's connection
//! ended (or a change to any file in a step of a handover, a function that
//! names a point), follows each call to one, and keeps every such write or
//! call in a handover followed by a point:
//!
//! - `^d` in a plain spyc, and `:upgrade` there: `detach.saved` (the session
//!   saved as no running spyc's), `session.token-saved` (the session jar's
//!   token written, the jar not yet started), `detach.jar-started` (the
//!   session's jar runs, its spyc waiting for this one's jars),
//!   `detach.released` (a jar let go, once per tab, task and `!` capture), and
//!   `detach.kept` (the session saved again as this spyc's when its jar
//!   didn't start, or a later try couldn't be saved).
//! - `:upgrade` in spyc's own jar: `upgrade.saved`, `upgrade.released` (once
//!   per tab, task and capture).
//! - `:detach project`: `move.saved` (the new session on disk),
//!   `session.token-saved`, `move.jar-started` (the new session's jar runs,
//!   its spyc waiting for this one's jars), `move.released` (once per tab),
//!   `move.resaved` (this session saved without the project), or
//!   `move.kept` (the new session's file removed when its jar didn't start).
//!   `:detach tab`: `move-tab.saved`, the same start, `move-tab.released`,
//!   `move-tab.resaved`, or `move.kept`.
//! - `:attach project` and `:attach tab`, in the spyc that gives its session
//!   up (`spyc/release`): `release.saved`, then, once its answer is
//!   written, `release.token-forgotten` and `release.released` (once per
//!   tab and task), or `release.kept` (the session saved again as this
//!   spyc's when there is no word that it was); in the spyc that takes it:
//!   `take.saved` and `take.removed` (the giver's file gone), or
//!   `take-tabs.saved` and `take-tabs.removed`.
//!
//! Two are a tab's start's, not a handover's. `start.asked` is in every first
//! hello to a new jar: the jar's start mark no longer saying that no owner
//! asked it (`jar::start_mark::asking`) and the hello not yet gone. A restore
//! reads that mark to tell whether a start ran anything. `start.forgotten`: the
//! jar of a start that failed known gone, its token forgotten and its mark not
//! yet, by a save, one made in a handover too, or a restart (#2050).
//!
//! What isn't a point: the context files and staging a release removes (none
//! says where a program runs); the MCP socket
//! `mcp::cleanup_socket` removes and the event log flushed and closed before
//! a handover (neither says where a program runs or whose it is); a stale
//! socket or name `session::start` removes (a jar that has ended);
//! `:name`, which is no handover; and a jar taken back, which writes nothing
//! a crash could lose. `tests/handover_faults.rs` kills spyc at each point and checks that
//! no jar is lost, no program starts twice, and the session comes back.
//!
//! A step of a handover starts a thread only through
//! `app::landing::spawn_worker`, which gives the thread a step of its own; the
//! static guard fails a step that calls anything else that starts one, itself
//! or through the functions it calls. A thread pool inside another crate
//! (the `ignore` crate's `build_parallel` walker, say) is out of the guard's
//! reach beyond its known entry points, so a step walks no files and calls
//! into no crate's pool. A listed starter that takes code to run names what
//! that code does (`HANDED_WORK`).
//!
//! The guard can't type a value, so a method call it can't place is a write
//! when a function by that name with a receiver reaches one through calls the
//! guard resolves. A method that reaches a write only through a second such
//! method call is out of the guard's reach, as are calls through stored values
//! (function pointers, trait objects, closures kept in a struct). The run-time
//! check covers only the handover's own thread and the workers it starts
//! through `spawn_worker`.

/// A point in a handover where a debug build may be made to crash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Point {
    DetachSaved,
    SessionTokenSaved,
    DetachJarStarted,
    DetachReleased,
    DetachKept,
    UpgradeSaved,
    UpgradeReleased,
    MoveSaved,
    MoveReleased,
    MoveResaved,
    MoveJarStarted,
    MoveTabSaved,
    MoveTabReleased,
    MoveTabResaved,
    MoveKept,
    ReleaseSaved,
    ReleaseTokenForgotten,
    ReleaseReleased,
    ReleaseKept,
    TakeSaved,
    TakeRemoved,
    TakeTabsSaved,
    TakeTabsRemoved,
    StartAsked,
    StartForgotten,
}

impl Point {
    /// The name `SPYC_HANDOVER_FAULT` gives it.
    #[cfg(any(debug_assertions, test))]
    pub const fn name(self) -> &'static str {
        match self {
            Self::DetachSaved => "detach.saved",
            Self::SessionTokenSaved => "session.token-saved",
            Self::DetachJarStarted => "detach.jar-started",
            Self::DetachReleased => "detach.released",
            Self::DetachKept => "detach.kept",
            Self::UpgradeSaved => "upgrade.saved",
            Self::UpgradeReleased => "upgrade.released",
            Self::MoveSaved => "move.saved",
            Self::MoveReleased => "move.released",
            Self::MoveResaved => "move.resaved",
            Self::MoveJarStarted => "move.jar-started",
            Self::MoveTabSaved => "move-tab.saved",
            Self::MoveTabReleased => "move-tab.released",
            Self::MoveTabResaved => "move-tab.resaved",
            Self::MoveKept => "move.kept",
            Self::ReleaseSaved => "release.saved",
            Self::ReleaseTokenForgotten => "release.token-forgotten",
            Self::ReleaseReleased => "release.released",
            Self::ReleaseKept => "release.kept",
            Self::TakeSaved => "take.saved",
            Self::TakeRemoved => "take.removed",
            Self::TakeTabsSaved => "take-tabs.saved",
            Self::TakeTabsRemoved => "take-tabs.removed",
            Self::StartAsked => "start.asked",
            Self::StartForgotten => "start.forgotten",
        }
    }
}

/// The variable that names the point.
#[cfg(debug_assertions)]
const VAR: &str = "SPYC_HANDOVER_FAULT";

/// The point `SPYC_HANDOVER_FAULT` names, and which time it is reached
/// that ends spyc (from 1).
#[cfg(debug_assertions)]
fn asked(value: Option<&str>) -> Option<(String, usize)> {
    let value = value?.trim();
    match value.rsplit_once(':') {
        Some((name, n)) => Some((name.to_string(), n.parse().ok().filter(|&n| n > 0)?)),
        None if value.is_empty() => None,
        None => Some((value.to_string(), 1)),
    }
}

/// What a handover writes that a later spyc reads to find or take a session,
/// or lets go, as a write tells [`wrote`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrote {
    /// A session saved: its manifest.
    Session,
    /// A session's file removed.
    SessionRemoved,
    /// A session jar's token written.
    Token,
    /// A session jar's token forgotten.
    TokenForgotten,
    /// A session's name written under spyc's state.
    Name,
    /// A session's own jar started.
    SessionJar,
    /// A new jar's start mark, no longer saying that no owner asked it.
    StartAsked,
    /// A jar's connection ended: the jar let go.
    Released,
}

/// The run-time half of the check (#1423): in a debug build, each step of a
/// handover ([`step`]) tracks on its thread the write it made last
/// ([`wrote`]) until a point clears it ([`reached`]). A write still pending
/// at the next write, or when the outermost step ends, fails an assertion
/// naming its kind and the line that made it, however the write was spelled.
#[cfg(debug_assertions)]
mod track {
    use std::cell::Cell;
    use std::panic::Location;

    thread_local! {
        /// How many steps of a handover are open on this thread.
        pub(super) static DEPTH: Cell<u32> = const { Cell::new(0) };
        /// The write made with no point after it yet, and where.
        pub(super) static PENDING: Cell<Option<(super::Wrote, &'static Location<'static>)>> =
            const { Cell::new(None) };
    }
}

/// A step of a handover, open on this thread until it drops: a debug build
/// checks that each write made meanwhile has a point after it.
#[must_use = "a step is checked when it drops"]
pub struct Step {
    #[cfg(debug_assertions)]
    opened: &'static std::panic::Location<'static>,
}

/// Open a step of a handover here (see [`Step`]).
#[track_caller]
pub fn step() -> Step {
    step_at(std::panic::Location::caller())
}

/// [`step`], opened at `opened`: a worker's step names where the step
/// that started it handed it the work (`app::landing::spawn_worker`).
pub fn step_at(opened: &'static std::panic::Location<'static>) -> Step {
    #[cfg(debug_assertions)]
    {
        track::DEPTH.with(|d| d.set(d.get() + 1));
        Step { opened }
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = opened;
        Step {}
    }
}

impl Drop for Step {
    fn drop(&mut self) {
        #[cfg(debug_assertions)]
        {
            let depth = track::DEPTH.with(|d| {
                let left = d.get().saturating_sub(1);
                d.set(left);
                left
            });
            if depth == 0
                && let Some((kind, at)) = track::PENDING.with(std::cell::Cell::take)
                && !std::thread::panicking()
            {
                fail(&format!(
                    "a handover step (opened at {}) wrote {kind:?} at {at} with no fault point after it",
                    self.opened
                ));
            }
        }
    }
}

/// A write a handover's later spyc reads, or a jar let go, `kind`: each of
/// the primitives at the bottom of those calls says so. In a step of a
/// handover, a debug build fails if the write before it has no point after
/// it. On a thread with no step open it does nothing: steps are per thread,
/// a worker a step starts through `app::landing::spawn_worker` gets one of
/// its own, and the static guard reports a raw thread a step starts.
#[track_caller]
pub fn wrote(kind: Wrote) {
    #[cfg(debug_assertions)]
    {
        let here = std::panic::Location::caller();
        if track::DEPTH.with(std::cell::Cell::get) == 0 {
            return;
        }
        if let Some((was, at)) = track::PENDING.with(|p| p.replace(Some((kind, here)))) {
            fail(&format!(
                "a handover wrote {was:?} at {at} with no fault point after it before it wrote \
                 {kind:?} at {here}"
            ));
        }
    }
    #[cfg(not(debug_assertions))]
    let _ = kind;
}

/// The run-time check failed: say so on standard error, which is the run's
/// log while spyc draws (a worker's panic is otherwise only noted), then
/// panic.
#[cfg(debug_assertions)]
fn fail(message: &str) -> ! {
    crate::stderr_capture::say(format_args!("spyc: {message}"));
    panic!("{message}");
}

/// Whether a step of a handover is open on this thread: a worker it starts
/// opens a step of its own (`app::landing::spawn_worker`), so the worker's
/// writes are checked as the step's are.
pub fn in_step() -> bool {
    #[cfg(debug_assertions)]
    {
        track::DEPTH.with(std::cell::Cell::get) > 0
    }
    #[cfg(not(debug_assertions))]
    false
}

/// The write just made needs no point: what it wrote is undone or left for
/// no spyc to read (a session jar that never came up, and its token).
pub fn kept() {
    #[cfg(debug_assertions)]
    track::PENDING.with(|p| p.set(None));
}

/// Whether `SPYC_HANDOVER_FAULT` asks for the probe `name`
/// (`probe.<name>`), in a debug build: a test's way to put a write with no
/// point after it into a handover, which the run-time check must find.
pub fn probe(name: &str) -> bool {
    #[cfg(debug_assertions)]
    {
        spyc_jar::knobs::var(VAR).is_ok_and(|v| v.trim() == format!("probe.{name}"))
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = name;
        false
    }
}

/// `point` is reached: the write before it has its point. In a debug build,
/// end spyc here with `SIGKILL` when `SPYC_HANDOVER_FAULT` names it, the
/// time it names.
#[cfg(debug_assertions)]
pub fn reached(point: Point) {
    use rustix::process::{Signal, getpid, kill_process};
    track::PENDING.with(|p| p.set(None));
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicUsize, Ordering};
    static ASKED: OnceLock<Option<(String, usize)>> = OnceLock::new();
    static SEEN: AtomicUsize = AtomicUsize::new(0);
    let Some((name, nth)) = ASKED.get_or_init(|| asked(spyc_jar::knobs::var(VAR).ok().as_deref()))
    else {
        return;
    };
    if point.name() != name || SEEN.fetch_add(1, Ordering::SeqCst) + 1 != *nth {
        return;
    }
    crate::stderr_capture::say(format_args!(
        "spyc: handover fault at {name}:{nth}, as {VAR} asked"
    ));
    // SIGKILL can't be caught or blocked: it is delivered before the call
    // returns, and nothing after it runs.
    let _ = kill_process(getpid(), Signal::KILL);
    loop {
        std::thread::park();
    }
}

#[cfg(not(debug_assertions))]
#[inline]
pub const fn reached(_: Point) {}

#[cfg(test)]
mod tests;
