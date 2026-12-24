//! A debug build's panic at a named point, for a test to reach a panic path
//! no input can, or its failure there.
//!
//! `SPYC_PANIC_AT=<point>` makes the thread that reaches `<point>` panic
//! there, the first time, as a bug at that place would; `<point>:<n>`, the
//! `n`th time. A point that fails ([`fails_at`]) returns an error there
//! instead. A release build reads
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
//! - `tui.jar-parts`: a start's host taking the parts of the jar it started
//!   or took back, on the start's worker, the program's output already taken
//!   (#2050). `tui.jar-parts.err` fails there.
//! - `tui.connect.err`: a start's connection to its jar, or a take-back's,
//!   just after the jar's welcome, fails (#2050).
//! - `tui.capture-start`: a `!` capture's start, on its worker, its program
//!   started in its jar (#2137).
//!
//! A point to wait at is a pause point (`crate::pause`), spyc's or the jar's.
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
    TuiJarParts,
    TuiJarPartsErr,
    TuiConnectErr,
    TuiCaptureStart,
}

impl Point {
    /// Every point.
    pub const ALL: [Self; 9] = [
        Self::AttachRelay,
        Self::AttachOutput,
        Self::TuiInput,
        Self::TuiCommand,
        Self::TuiStart,
        Self::TuiJarParts,
        Self::TuiJarPartsErr,
        Self::TuiConnectErr,
        Self::TuiCaptureStart,
    ];

    /// The name `SPYC_PANIC_AT` gives it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::AttachRelay => "attach.relay",
            Self::AttachOutput => "attach.output",
            Self::TuiInput => "tui.input",
            Self::TuiCommand => "tui.command",
            Self::TuiStart => "tui.start",
            Self::TuiJarParts => "tui.jar-parts",
            Self::TuiJarPartsErr => "tui.jar-parts.err",
            Self::TuiConnectErr => "tui.connect.err",
            Self::TuiCaptureStart => "tui.capture-start",
        }
    }
}

/// The variable that names the point.
#[cfg(debug_assertions)]
pub const VAR: &str = "SPYC_PANIC_AT";

/// `point` is reached: in a debug build, panic here the time
/// `SPYC_PANIC_AT` names, the first unless it says.
#[cfg(debug_assertions)]
pub fn reached(point: Point) {
    assert!(
        !asked_now(point),
        "a panic at {}, as {VAR} asked",
        point.name()
    );
}

/// `point` is reached where it can fail: in a debug build, whether to fail
/// here, the time `SPYC_PANIC_AT` names.
#[cfg(debug_assertions)]
pub fn fails_at(point: Point) -> bool {
    asked_now(point)
}

/// Whether this is the time `SPYC_PANIC_AT` names `point` for.
#[cfg(debug_assertions)]
fn asked_now(point: Point) -> bool {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU32, Ordering};
    static ASKED: OnceLock<Option<(String, u32)>> = OnceLock::new();
    static HITS: AtomicU32 = AtomicU32::new(0);
    let asked = ASKED.get_or_init(|| {
        crate::knobs::var(VAR)
            .ok()
            .map(|v| asked_at(v.trim()))
            .filter(|(name, _)| !name.is_empty())
    });
    let Some((name, nth)) = asked else {
        return false;
    };
    if name != point.name() {
        return false;
    }
    HITS.fetch_add(1, Ordering::SeqCst) + 1 == *nth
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

#[cfg(not(debug_assertions))]
#[inline]
pub const fn fails_at(_: Point) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With `SPYC_PANIC_AT` unset, as in every run but a test's that sets it
    /// on a child, every point is passed.
    #[test]
    fn a_point_does_nothing_unasked() {
        assert!(
            std::env::var_os(VAR).is_none(),
            "the test runs with it unset"
        );
        for point in Point::ALL {
            reached(point);
            assert!(!fails_at(point), "{} failed unasked", point.name());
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
