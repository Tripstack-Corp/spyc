//! A debug build's panic at a named point, for a test to reach a panic path
//! no input can.
//!
//! `SPYC_PANIC_AT=<point>` makes the thread that reaches `<point>` panic
//! there, the first time, as a bug at that place would. A release build reads
//! no variable and its points do nothing, as `SPYC_HANDOVER_FAULT` is for a
//! handover and `SPYC_JAR_RESUME_FAULT` for the jar's resume.
//!
//! The points, each with the finding of the 3.0 review it lets a test reach:
//! - `attach.relay`: the attach client (`spyc attach`, `spyc-jar attach`),
//!   its terminal raw, before it relays anything (G8b).
//! - `attach.output`: the attach client's thread that writes the program's
//!   output to the terminal, at the first output (G8c).
//! - `tui.input`: spyc's input reader, at the first key it reads (G8d).
//!
//! `app::mod_tests`' `every_panic_point_is_placed_and_tested` holds each point
//! to one place in the code and a test that names it.

/// A place a debug build may be made to panic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Point {
    AttachRelay,
    AttachOutput,
    TuiInput,
}

impl Point {
    /// Every point.
    pub const ALL: [Self; 3] = [Self::AttachRelay, Self::AttachOutput, Self::TuiInput];

    /// The name `SPYC_PANIC_AT` gives it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::AttachRelay => "attach.relay",
            Self::AttachOutput => "attach.output",
            Self::TuiInput => "tui.input",
        }
    }
}

/// The variable that names the point.
pub const VAR: &str = "SPYC_PANIC_AT";

/// `point` is reached: in a debug build, panic here the first time when
/// `SPYC_PANIC_AT` names it.
#[cfg(debug_assertions)]
pub fn reached(point: Point) {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, Ordering};
    static ASKED: OnceLock<Option<String>> = OnceLock::new();
    static DONE: AtomicBool = AtomicBool::new(false);
    let asked = ASKED.get_or_init(|| {
        std::env::var(VAR)
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    });
    let asked_here = asked.as_deref() == Some(point.name());
    assert!(
        !asked_here || DONE.swap(true, Ordering::SeqCst),
        "a panic at {}, as {VAR} asked",
        point.name()
    );
}

#[cfg(not(debug_assertions))]
#[inline]
pub const fn reached(_: Point) {}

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
        }
    }

    #[test]
    fn each_point_has_its_own_name() {
        let mut names: Vec<&str> = Point::ALL.iter().map(|p| p.name()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), Point::ALL.len());
    }
}
