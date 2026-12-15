//! A debug build's panic at a named point, for a test to reach a panic path
//! no input can.
//!
//! `SPYC_PANIC_AT=<point>` makes the thread that reaches `<point>` panic
//! there, the first time, as a bug at that place would; `<point>:<n>`, the
//! `n`th time. A release build reads
//! no variable and its points do nothing, as `SPYC_HANDOVER_FAULT` is for a
//! handover and `SPYC_JAR_RESUME_FAULT` for the jar's resume.
//!
//! The points, each with the finding of the 3.0 review it lets a test reach:
//! - `attach.relay`: the attach client (`spyc attach`, `spyc-jar attach`),
//!   its terminal raw, before it relays anything (G8b).
//! - `attach.output`: the attach client's thread that writes the program's
//!   output to the terminal, at the first output (G8c).
//! - `tui.input`: spyc's input reader, at the first F12 it reads, a key no
//!   other test types (G8d).
//! - `tui.command`: spyc's UI thread, at the first `:` command it runs, its
//!   tabs' jars linked (#1875).
//! - `tui.start`: a tab's start, on its worker, its program started in its
//!   jar (#1875).
//!
//! `SPYC_PAUSE_AT=<point>:<path>` makes the thread that reaches `<point>`
//! wait there, the first time, until `<path>` (a FIFO the test made) is
//! opened for writing and closed: a test acts while spyc stands at that
//! point, and lets it go on when it is done, with no clock deciding either.
//! - `app.new`: just before `App::new`, the terminal already taken (G8i).
//! - `release.answer`: spyc's socket thread, holding the loop's answer to
//!   `spyc/release` before it writes it to the spyc that asked (#1943).
//! - `release.written`: the same thread once that write has returned,
//!   before it tells the loop how it went.
//! - `move.resaved`: `:detach project`, every moved jar let go and this
//!   session saved without the project, before the moved session's own jar
//!   starts (#1965).
//! - `orphans.found`: the look for jars no spyc owns, on its worker, between
//!   reading the jars and reading the saved sessions (#1965).
//!
//! `app::mod_tests`' `every_panic_point_is_placed_and_tested` holds each point
//! to one place in the code and a test that names it.

/// A place a debug build may be made to panic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Point {
    AttachRelay,
    AttachOutput,
    TuiInput,
    TuiCommand,
    TuiStart,
    AppNew,
    ReleaseAnswer,
    ReleaseWritten,
    MoveResaved,
    OrphansFound,
}

impl Point {
    /// Every point.
    pub const ALL: [Self; 10] = [
        Self::AttachRelay,
        Self::AttachOutput,
        Self::TuiInput,
        Self::TuiCommand,
        Self::TuiStart,
        Self::AppNew,
        Self::ReleaseAnswer,
        Self::ReleaseWritten,
        Self::MoveResaved,
        Self::OrphansFound,
    ];

    /// The name `SPYC_PANIC_AT` gives it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::AttachRelay => "attach.relay",
            Self::AttachOutput => "attach.output",
            Self::TuiInput => "tui.input",
            Self::TuiCommand => "tui.command",
            Self::TuiStart => "tui.start",
            Self::AppNew => "app.new",
            Self::ReleaseAnswer => "release.answer",
            Self::ReleaseWritten => "release.written",
            Self::MoveResaved => "move.resaved",
            Self::OrphansFound => "orphans.found",
        }
    }
}

/// The variable that names the point.
pub const VAR: &str = "SPYC_PANIC_AT";

/// `point` is reached: in a debug build, panic here the time
/// `SPYC_PANIC_AT` names, the first unless it says.
#[cfg(debug_assertions)]
pub fn reached(point: Point) {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU32, Ordering};
    static ASKED: OnceLock<Option<(String, u32)>> = OnceLock::new();
    static HITS: AtomicU32 = AtomicU32::new(0);
    let asked = ASKED.get_or_init(|| {
        std::env::var(VAR)
            .ok()
            .map(|v| asked_at(v.trim()))
            .filter(|(name, _)| !name.is_empty())
    });
    let Some((name, nth)) = asked else {
        return;
    };
    if name != point.name() {
        return;
    }
    let hit = HITS.fetch_add(1, Ordering::SeqCst) + 1;
    assert!(hit != *nth, "a panic at {}, as {VAR} asked", point.name());
}

/// A point and which time it is reached to panic at, as `SPYC_PANIC_AT`
/// names them: `<point>` the first time, `<point>:<n>` the `n`th.
#[cfg(debug_assertions)]
fn asked_at(value: &str) -> (String, u32) {
    match value.rsplit_once(':').map(|(name, n)| (name, n.parse())) {
        Some((name, Ok(n))) => (name.to_string(), n),
        _ => (value.to_string(), 1),
    }
}

#[cfg(not(debug_assertions))]
#[inline]
pub const fn reached(_: Point) {}

/// The variable that names a point to wait at, and the FIFO that lets it go.
pub const PAUSE_VAR: &str = "SPYC_PAUSE_AT";

/// `point` is reached: in a debug build, wait here the first time when
/// `SPYC_PAUSE_AT` names it, until its FIFO is written to and closed.
#[cfg(debug_assertions)]
pub fn paused(point: Point) {
    use std::io::Read;
    use std::sync::atomic::{AtomicBool, Ordering};
    static DONE: AtomicBool = AtomicBool::new(false);
    let Ok(asked) = std::env::var(PAUSE_VAR) else {
        return;
    };
    let Some((name, path)) = asked.split_once(':') else {
        return;
    };
    if name != point.name() || DONE.swap(true, Ordering::SeqCst) {
        return;
    }
    // Opening a FIFO to read waits for its writer; reading ends as it closes.
    if let Ok(mut fifo) = std::fs::File::open(path) {
        let _ = fifo.read_to_end(&mut Vec::new());
    }
}

#[cfg(not(debug_assertions))]
#[inline]
pub const fn paused(_: Point) {}

#[cfg(test)]
mod tests {
    use super::*;

    /// With `SPYC_PANIC_AT` unset, as in every run but a test's that sets it
    /// on a child, every point is passed.
    #[test]
    fn a_point_does_nothing_unasked() {
        assert!(
            std::env::var_os(VAR).is_none() && std::env::var_os(PAUSE_VAR).is_none(),
            "the test runs with them unset"
        );
        for point in Point::ALL {
            reached(point);
            paused(point);
        }
    }

    #[test]
    fn a_point_is_asked_for_at_the_time_named() {
        assert_eq!(asked_at("tui.start"), ("tui.start".to_string(), 1));
        assert_eq!(asked_at("tui.start:3"), ("tui.start".to_string(), 3));
    }

    #[test]
    fn each_point_has_its_own_name() {
        let mut names: Vec<&str> = Point::ALL.iter().map(|p| p.name()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), Point::ALL.len());
    }
}
