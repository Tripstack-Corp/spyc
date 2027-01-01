//! Programs that end and leave a job running.

use std::path::Path;

use super::{each_look_until_gone, held_until, looks, sh_c, until_gone};

/// Starts a job in a process group of its own, which holds the terminal
/// until its end or the cap, prints the job's pid as `bg=PID`, then ends
/// with 3.
pub fn leaves_a_job_on_its_terminal() -> String {
    format!(
        "set -m; sh -c 'n=0; while [ $n -lt {looks} ] && [ -t 0 ]; do n=$((n+1)); sleep 1; done' & echo \"bg=$!\" || exit 1; exit 3",
        looks = looks(1)
    )
}

/// Starts a job as [`leaves_a_job_on_its_terminal`] does and prints its pid so,
/// then ends with 3 when it is hung up on, as a shell does, or told to end, the
/// job left running.
pub fn leaves_a_job_when_told_to_end() -> String {
    format!(
        "set -m; trap 'exit 3' HUP TERM; sh -c 'n=0; while [ $n -lt {looks} ] && [ -t 0 ]; do n=$((n+1)); sleep 1; done' & echo \"bg=$!\" || exit 1; n=0; while [ $n -lt {short} ] && [ -t 0 ]; do n=$((n+1)); sleep 0.1; done",
        looks = looks(1),
        short = looks(10)
    )
}

/// Starts a job as [`leaves_a_job_on_its_terminal`] does and prints its pid so, both
/// ignoring what asks them to end, then ends with 3 once `dir` goes, the job left
/// running.
pub fn leaves_a_job_deaf_to_asks(dir: &Path) -> String {
    format!(
        "trap '' HUP TERM; set -m; sh -c 'n=0; while [ $n -lt {looks} ] && [ -t 0 ]; do n=$((n+1)); sleep 1; done' & echo \"bg=$!\" || exit 1; {gone}; exit 3",
        looks = looks(1),
        gone = until_gone(dir)
    )
}

/// Starts a job in its own process group and ends with 0 once `dir/go`
/// exists, the job left running until `dir` goes. The job has no terminal
/// and notes its pid in `dir/job`; it adds `ready` to `dir/said` once it
/// listens, then `hup` for each hangup it takes and `usr1` for each
/// `SIGUSR1`, the hangups that came before it first. The program itself
/// ignores the hangup.
///
/// Its traps only count, and its loop notes. A trap's action can't check a
/// write: when a second signal comes during it, busybox's `sh` and dash give
/// its command the status of the one the first signal interrupted, here a
/// `sleep` the hangup killed.
pub fn leaves_a_job_in_its_group(dir: &Path) -> String {
    let d = dir.display();
    let note = format!(
        "t=$u; while [ $i -lt $h ]; do i=$((i+1)); echo hup >> {d}/said || exit 1; done; \
         while [ $j -lt $t ]; do j=$((j+1)); echo usr1 >> {d}/said || exit 1; done; "
    );
    format!(
        "(h=0; u=0; i=0; j=0; trap 'h=$((h+1))' HUP; trap 'u=$((u+1))' USR1; echo ready >> {d}/said || exit 1; {gone}) </dev/null >/dev/null 2>&1 & echo $! > {d}/job || exit 1; trap '' HUP; {wait}",
        gone = each_look_until_gone(dir, &note),
        wait = held_until(&dir.join("go")),
    )
}

/// A pane's command that starts a job in a process group of its own, in its
/// session, which ignores the hangup and runs while `hold` exists, up to the
/// cap; writes what it sees as `$name` to `out`, renamed into place; and
/// waits for the job before it ends. A kill of the program's group leaves the
/// job running. With `hold` in its test's directory, it ends once that goes.
pub fn writes_a_variable_leaving_a_job(name: &str, out: &Path, hold: &Path) -> String {
    sh_c(&format!(
        "set -m; (trap \"\" HUP; n=0; while [ -e {hold} ] && [ $n -lt {looks} ]; do n=$((n+1)); sleep 0.05; done) & \
         printf %s \"${{{name}-unset}}\" > {out}.tmp || exit 1; mv {out}.tmp {out}; wait",
        hold = hold.display(),
        out = out.display(),
        looks = looks(20)
    ))
}
