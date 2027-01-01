//! The stand-ins between spyc and a remote test host: an `ssh` that holds what
//! spyc sends or is answered, and a program held on the host's side.

use std::path::Path;

use super::{CAP_JOB, waits_for};

/// A program on a remote test host's `PATH` in place of a system one
/// (`tests/common/ssh_host.rs`): capped, it runs `before`, a shell line given the
/// program's input and output, touches `began`, waits for `go` as
/// [`gated_jar`](super::gated_jar) does, and ends with `then`, a shell line that
/// has the program's arguments.
pub fn far_side_held(began: &Path, go: &Path, before: &str, then: &str) -> String {
    let (began, waits) = (began.display(), waits_for(go));
    format!("#!/bin/sh\n{CAP_JOB}\n{before}\n: > '{began}' || exit 1\n{waits}\n{then}\n")
}

/// An `ssh` that runs `ssh`, the first remote tab's start sent through it held
/// until `go` exists, before anything of it goes; the directory `held` says
/// that it holds one.
pub fn ssh_holding_a_start(held: &Path, go: &Path, ssh: &Path) -> String {
    let (held, waits, ssh) = (held.display(), waits_for(go), ssh.display());
    format!(
        "#!/bin/sh\ncase \"$*\" in *--detach*) if mkdir '{held}' 2>/dev/null; then\n{CAP_JOB}\n{waits}\nfi;; esac\nexec '{ssh}' \"$@\"\n",
    )
}

/// An `ssh` that runs `ssh`, each login (a master's start) adding its pid to
/// `pids` and then held until `go` exists, as at a host that answers nothing.
pub fn ssh_holding_its_logins(pids: &Path, go: &Path, ssh: &Path) -> String {
    let (pids, waits, ssh) = (pids.display(), waits_for(go), ssh.display());
    format!(
        "#!/bin/sh\ncase \"$*\" in *ControlMaster=yes*) echo $$ >> '{pids}' || exit 1\n{CAP_JOB}\n{waits}\n;; esac\nexec '{ssh}' \"$@\"\n",
    )
}

/// An `ssh` that runs `ssh`, and once it has sent a far start and the start has
/// answered touches `began` and keeps the answer until `go` exists, giving up
/// once `go`'s directory or the test process has gone.
pub fn ssh_answering_on_go(began: &Path, go: &Path, ssh: &Path) -> String {
    let (began, waits, ssh) = (began.display(), waits_for(go), ssh.display());
    format!(
        "#!/bin/sh\ncase \"$*\" in *--detach*) ;; *) exec '{ssh}' \"$@\";; esac\n{CAP_JOB}\n'{ssh}' \"$@\"; rc=$?\n: > '{began}'\n{waits}\nexit $rc\n",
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
