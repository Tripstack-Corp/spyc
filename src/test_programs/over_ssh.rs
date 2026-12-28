//! The stand-ins between spyc and a remote test host: an `ssh` that holds what
//! spyc sends or is answered, and a program held on the host's side.

use std::path::Path;

use super::CAP_JOB;

/// A program on a remote test host's `PATH` in place of a system one
/// (`tests/common/ssh_host.rs`): capped, it runs `before`, a shell line given the
/// program's input and output, touches `began`, waits for `go` as
/// [`gated_jar`](super::gated_jar) does, and fails, as the step it stood in for.
pub fn far_side_held(began: &Path, go: &Path, before: &str) -> String {
    format!(
        "#!/bin/sh\n{CAP_JOB}\n{before}\n: > '{began}' || exit 1\nwhile [ ! -e '{go}' ]; do [ -d '{dir}' ] && kill -0 {test} 2>/dev/null || exit 1; sleep 0.05; done\nkill $! 2>/dev/null\nexit 1\n",
        began = began.display(),
        go = go.display(),
        dir = go.parent().expect("a directory").display(),
        test = std::process::id(),
    )
}

/// An `ssh` that runs `ssh`, the first remote tab's start sent through it held
/// until `go` exists, before anything of it goes; the directory `held` says
/// that it holds one.
pub fn ssh_holding_a_start(held: &Path, go: &Path, ssh: &Path) -> String {
    format!(
        "#!/bin/sh\ncase \"$*\" in *--detach*) if mkdir '{held}' 2>/dev/null; then\n\
         {CAP_JOB}\n\
         while [ ! -e '{go}' ]; do [ -d '{dir}' ] && kill -0 {test} 2>/dev/null || exit 1; sleep 0.05; done\n\
         kill $! 2>/dev/null\n\
         fi;; esac\nexec '{ssh}' \"$@\"\n",
        held = held.display(),
        go = go.display(),
        dir = go.parent().expect("a directory").display(),
        test = std::process::id(),
        ssh = ssh.display(),
    )
}

/// An `ssh` that runs `ssh`, and once it has sent a far start and the start has
/// answered touches `began` and keeps the answer until `go` exists, giving up
/// once `go`'s directory or the test process has gone.
pub fn ssh_answering_on_go(began: &Path, go: &Path, ssh: &Path) -> String {
    format!(
        "#!/bin/sh\ncase \"$*\" in *--detach*) ;; *) exec '{ssh}' \"$@\";; esac\n{CAP_JOB}\n'{ssh}' \"$@\"; rc=$?\n: > '{began}'\nwhile [ ! -e '{go}' ]; do [ -d '{dir}' ] && kill -0 {test} 2>/dev/null || exit 1; sleep 0.05; done\nkill $! 2>/dev/null\nexit $rc\n",
        ssh = ssh.display(),
        began = began.display(),
        go = go.display(),
        dir = go.parent().expect("a directory").display(),
        test = std::process::id(),
    )
}

/// An `ssh` that runs `ssh`, but while `silent` exists touches `asked` and says
/// nothing until `silent` goes, giving up once its directory or the test process
/// has gone.
pub fn ssh_silent_while(silent: &Path, asked: &Path, ssh: &Path) -> String {
    format!(
        "#!/bin/sh\n[ -e '{silent}' ] || exec '{ssh}' \"$@\"\n{CAP_JOB}\n: > '{asked}'\nwhile [ -e '{silent}' ]; do [ -d '{dir}' ] && kill -0 {test} 2>/dev/null || exit 1; sleep 0.05; done\nkill $! 2>/dev/null\nexec '{ssh}' \"$@\"\n",
        silent = silent.display(),
        asked = asked.display(),
        dir = silent.parent().expect("a directory").display(),
        test = std::process::id(),
        ssh = ssh.display(),
    )
}
