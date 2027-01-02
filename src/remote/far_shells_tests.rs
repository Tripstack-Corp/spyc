//! The shells a far side's `sh` may be, of those here, for the tests of the scripts that
//! a host runs.

use std::path::PathBuf;

use crate::fork_lock::{Fork as _, tool, write_program};

/// Each of them, the system's own `sh` first.
pub fn all() -> Vec<PathBuf> {
    let shells = ["sh", "dash", "bash", "busybox", "zsh"].map(tool);
    assert!(shells[0].is_file(), "every system has one");
    shells.into_iter().filter(|shell| shell.is_file()).collect()
}

/// Those of [`all`] that run the first program of a name on `PATH`, as a test that has a
/// stand-in for one needs: Ubuntu's busybox runs its own, whatever the `PATH` holds.
pub fn that_run_stand_ins() -> Vec<PathBuf> {
    use std::os::unix::process::CommandExt as _;
    let dir = tempfile::tempdir().expect("a directory");
    write_program(dir.path().join("cat"), "#!/bin/sh\necho ours\n").expect("a program");
    let all = all();
    let run: Vec<PathBuf> = (all.iter())
        .filter(|shell| {
            let out = std::process::Command::new(shell)
                .arg0("sh")
                .args(["-c", "cat"])
                .env("PATH", dir.path())
                .stdin(std::process::Stdio::null())
                .fork_output();
            out.expect("run a shell").stdout == b"ours\n"
        })
        .cloned()
        .collect();
    assert_eq!(run.first(), all.first(), "the system's own `sh` does");
    run
}
