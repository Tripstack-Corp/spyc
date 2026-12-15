//! A debug build's pause points, for a test that holds spyc between two steps
//! whose order matters and looks, from another spyc, at what the order
//! protects (the SPYC-TRAPs `jar-start-marked-first` and
//! `jar-look-reads-sessions-last`), the window between a take-back's
//! tries (#1793), and `app.new`, just before `App::new` with the terminal
//! already taken (G8i). They are the jar's mechanism
//! (`spyc_jar::pause`), asked for by spyc's own variables: spyc stops at a
//! point named in `SPYC_PAUSE` (comma-separated), once per process, when the
//! test has made a FIFO named after it in `SPYC_PAUSE_DIR`, until the test
//! closes its end. No clock ends the pause. spyc passes neither variable on
//! to anything it starts. A release build holds no pause point.

/// Stop at the pause point `name` when a debug build is asked to.
#[cfg(debug_assertions)]
pub fn at(name: &'static str) {
    spyc_jar::pause::at_in(&spyc_jar::pause::SPYC, name);
}

#[cfg(not(debug_assertions))]
pub const fn at(_: &'static str) {}
