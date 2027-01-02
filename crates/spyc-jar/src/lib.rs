//! `spyc-jar`: the process that holds one spyc pane's program and its PTY,
//! relays its bytes to the spyc that owns it, and outlives that spyc. Of the
//! program's output it follows only the kitty keyboard flags, to know who
//! turned them on (`jar/kitty.rs`). The design is `docs/JAR_PROTOCOL.md`, whose
//! version 1 is frozen.
//!
//! Internal to spyc: this crate's Rust API isn't a public interface. Its
//! version is spyc's, and any release may change any of it.
//!
//! - [`proto`]: the frames on the jar's socket, and the messages they carry.
//! - [`state`]: what a jar is, apart from its threads and descriptors.
//! - [`jar`]: the jar itself: the program, the event log, the owner's lease.
//! - [`pty`]: the program's PTY, opened and spawned without `unsafe`.
//! - [`handover`] and [`upgrade`]: the jar replacing its own binary across
//!   `exec`, and the blob that carries it; [`store`]: the one file an upgrade
//!   runs; `validation`: what the new binary's check answers; `holder`: the
//!   child that keeps the sockets across the `exec`; `resume`: the new image
//!   taking over; `held`: a new image that couldn't resume, holding the program
//!   it was handed.
//! - [`lock`]: the lock a jar holds beside its socket for its life, which
//!   tells a busy jar from a gone one; [`limits`]: the time limits a client
//!   relies on.
//! - [`client`]: the owner's end of the socket, for spyc and the tests, and
//!   the client rule every client keeps through it (`client/rule.rs`).
//! - [`clean`]: text neither spyc nor the jar wrote, made fit to show: the
//!   one cleaner both use (#1868).
//! - `clean_slate`: what a jar's start leaves behind of its starter (#1845).
//! - [`attach`]: the attach client, a raw relay to a real terminal.
//! - [`cli`]: the `spyc-jar` command line.
//! - `awaited`: a reader that looks for input before each read (#2582).
//! - [`last_word`]: the terminal's writer, and the signal handler that writes after it.
//! - `threads`: every thread the crate starts, the OS's refusal an error.
//! - [`pause`]: a debug build's pause points, the jar's and spyc's, for
//!   tests.
//! - [`panic_at`]: a debug build's panic at a named point, for the tests.
//! - [`knobs`]: a debug build's knobs, every one read there; a spyc started
//!   with one `exec`s itself without it, so nothing it starts gets one.
//! - [`program_env`]: the variables a tab's program is never given.
//! - `patience`: a test's wait for a state, under a hang guard, for this
//!   crate's tests and, behind the `test-support` feature, spyc's.
//! - `dead_socket`: a socket that refuses every connection, for the same tests.
//! - [`fork_gate`]: the lock no process forks under while one of those tests
//!   writes a program; nothing outside a test's process.
//! - [`record`]: a jar's log of how it failed, beside its socket.
//! - [`said`]: what goes on standard error, a write that fails ending nothing.
//! - [`child_end`]: whether a child has ended, a stop never taken for it.
//! - [`groups`]: a process group a signal is to go to, seen to be its
//!   terminal's still.
//! - [`process`]: what the jar asks about another process, a 0 the kernel
//!   answers kept a number; [`spawn`]: a child started with only the
//!   descriptors it's handed (#1614).
//!
//! `tests/wire_v1.rs` pins version 1's bytes and `tests/v1_numbers.rs` its
//! numbers; the `jar_frame`,
//! `jar_handover`, `jar_start` and `jar_handover_lines` fuzz targets hammer
//! every parser a jar has, and the encoders back to the same bytes.

#![forbid(unsafe_code)]
// Standard error is written through `said`.
#![warn(clippy::print_stderr)]

/// This crate's version, as `describe` gives it and spyc names a store entry.
pub const PACKAGE_VERSION: &str = env!("CARGO_PKG_VERSION");

pub mod attach;
pub mod awaited;
pub mod child_end;
pub mod clean;
mod clean_slate;
pub mod cli;
pub mod client;
#[cfg(any(test, feature = "test-support"))]
pub mod dead_socket;
pub mod fork_gate;
pub mod groups;
pub mod handover;
mod held;
mod holder;
pub mod jar;
pub mod knobs;
pub mod last_word;
pub mod limits;
pub mod lock;
pub mod panic_at;
#[cfg(any(test, feature = "test-support"))]
pub mod patience;
pub mod pause;
pub mod process;
pub mod program_env;
pub mod proto;
pub mod pty;
pub mod record;
mod resume;
pub mod said;
pub mod spawn;
pub mod started_by;
pub mod state;
pub mod store;
mod threads;
pub mod upgrade;
mod validation;

pub use clean_slate::hear_window_changes;

/// What the fuzz targets reach that the crate keeps to itself.
#[doc(hidden)]
pub mod fuzz {
    pub use crate::resume::holder_of;
    pub use crate::validation::proves;

    /// Whether a decoded blob carries how long the jar has had no owner.
    #[must_use]
    pub const fn ownerless(h: &crate::handover::Handover) -> bool {
        h.state.ownerless_since.is_some()
    }

    /// Clears it: it crosses as time elapsed, so two encodings differ in it.
    pub const fn clear_ownerless(h: &mut crate::handover::Handover) {
        h.state.ownerless_since = None;
    }
}
