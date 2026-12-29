//! What spyc and a jar say on standard error.
//!
//! Never with `eprintln!`, which panics where the write fails (a full disk
//! under spyc's log, a terminal that has gone), and so ends a thread that may
//! owe an answer (#1612, #2529). `clippy::print_stderr`, on in both crates, holds the code to it.

use std::io::Write as _;

/// Say `line` on standard error, dropped where it can't be written.
pub fn say(line: impl std::fmt::Display) {
    say_text(format_args!("{line}\n"));
}

/// [`say`], of `text` as it is: no newline is added.
pub fn say_text(text: impl std::fmt::Display) {
    let _ = write!(std::io::stderr(), "{text}");
}
