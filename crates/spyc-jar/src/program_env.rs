//! The variables a program in a tab is never given, whatever started spyc or
//! the jar: the one list every start of a program or a jar goes through.

use std::ffi::OsStr;
use std::process::Command;

/// A service manager's word to the service it started, which a program that
/// speaks its protocol would take for its own (#1850); and the size of the
/// terminal spyc was started in, which isn't the tab's and can't follow a
/// resize, where the tab's PTY has the size (#1849). And the mark Claude Code
/// puts on what it starts, for a spyc started by one: a `claude` in the tab is
/// no part of that Claude Code's turn, and would take itself for one (#1815).
const NOT_PASSED: [&str; 8] = [
    "NOTIFY_SOCKET",
    "LISTEN_FDS",
    "LISTEN_PID",
    "LISTEN_FDNAMES",
    "INVOCATION_ID",
    "COLUMNS",
    "LINES",
    "CLAUDECODE",
];

/// Whether a tab's program is given the variable `key` when its starter has
/// it: not one of these, nor a debug knob ([`crate::knobs`]).
pub fn passed_on(key: &OsStr) -> bool {
    !NOT_PASSED.iter().any(|name| key == *name) && crate::knobs::passed_on(key)
}

/// Take what [`passed_on`] refuses out of `cmd`'s environment.
pub fn scrub(cmd: &mut Command) {
    for name in NOT_PASSED {
        cmd.env_remove(name);
    }
    crate::knobs::scrub(cmd);
}
