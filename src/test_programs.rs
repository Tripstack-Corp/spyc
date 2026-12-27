//! The programs a test runs in a jar or a pane that could outlive their
//! terminal, and the stand-ins it starts a jar through: every loop, wait,
//! flood and program that ignores the hangup, named here so each is known
//! to end. A single command (`cat`, `exec cat`, `sleep 1000`) stays in the
//! test that runs it. A test's process can die without a drop running, its
//! jar can be killed, and a program left on a dead terminal must still end:
//! on macOS `/bin/sh` is bash 3.2, which keeps each failed `printf` in its
//! buffer, so a loop printing to a dead terminal grows without end.
//!
//! Every program here keeps to four rules:
//!
//! - it has a cap: it ends on its own within [`CAP_SECS`] seconds, or the
//!   `SPYC_TEST_PROGRAM_CAP` a test of the cap sets, whatever its terminal
//!   does: [`CAP_JOB`] runs beside it, or a loop it runs counts to it;
//! - it checks its writes: every `echo` and `printf` is followed by
//!   `|| exit 1`, so a failed write ends it, and a loop that reads ends at its
//!   input's end;
//! - it never waits busily: a wait sleeps between looks, and one for input
//!   blocks on the read;
//! - a look at its terminal (`[ -t 0 ]`) is extra, never what ends it: macOS
//!   passes it while the terminal's session leader lives. One whose point is
//!   to outlive its terminal ends once its test's directory goes.
//!
//! [`catalog`] lists every one; `tests/jar_process/programs.rs` runs each on
//! a terminal whose other end is closed, and on a live one with a cap of two
//! seconds, and holds each to ending. One file for every test crate, as
//! `crate::patience` is: the library's tests reach it as `crate::test_programs`,
//! an integration test includes it with
//! `#[path = "../src/test_programs.rs"] mod test_programs;`.
//! `test_program_guard` checks every write, keeps single commands out and keeps
//! shell loops out of tests anywhere else.
#![allow(
    dead_code,
    reason = "each test crate that includes this file uses only part of it"
)]

use std::path::Path;

/// A program's cap when the test sets none: five minutes.
pub const CAP_SECS: u32 = 300;

/// The variable a test of the cap sets: a program's cap, in seconds.
pub const CAP_VAR: &str = "SPYC_TEST_PROGRAM_CAP";

/// The job that caps a program, the first command of its script. Each
/// second it looks whether the shell (`$$`) is still there; once the cap
/// has passed with it there, it kills the group the shell leads, or the
/// shell alone when it leads none. It holds no terminal and outlasts the
/// hangup, so a program that ignores it keeps its cap, and it ends itself
/// within a second of the shell. It holds no quote, so it goes into an
/// `sh -c '…'` and a TOML string alike: `trap : HUP` keeps the job through
/// a hangup that ends its `sleep`.
///
/// On macOS a group's kill sent from inside it ends the sender and can miss
/// older members, the shell among them (#1895). So the job first kills each
/// member by pid, passing over itself: the one whose `USR1` it gets
/// (`me`). It lists them before the first kill, since the shell's end hangs
/// up the terminal, which would end a `ps` started after it. A line of
/// `ps` counts only when its group is the shell's and its pid a number over
/// 1: a `case`, as a `[` that can't read its words is an error, and an
/// error must not name a member. Each pattern opens with `(`, which bash
/// 3.2 needs inside `$( )`. The group's kill then takes the job, and
/// whatever was started since the list.
pub const CAP_JOB: &str = "(trap : HUP; n=0; while [ $n -lt ${SPYC_TEST_PROGRAM_CAP:-300} ] && kill -0 $$ 2>/dev/null; do n=$((n+1)); sleep 1; done; [ $n -lt ${SPYC_TEST_PROGRAM_CAP:-300} ] || { trap me=1 USR1; for p in $(ps -A -o pid=,pgid= | while read p g; do case $g in ($$) ;; (*) continue;; esac; case $p in (0*|1|*[!0-9]*) continue;; esac; echo $p || exit 1; done); do me=; kill -USR1 $p; [ $me ] || kill -KILL $p; done; kill -KILL -$$ || kill -KILL $$; }) </dev/null >/dev/null 2>&1 &";

/// `body`, capped: [`CAP_JOB`] first.
fn capped(body: &str) -> String {
    format!("{CAP_JOB} {body}")
}

/// A count of `per_sec` looks a second up to the cap, for a loop that
/// counts to it.
fn looks(per_sec: u32) -> String {
    format!("$((${{SPYC_TEST_PROGRAM_CAP:-{CAP_SECS}}} * {per_sec}))")
}

/// `script` as one word of a shell's command line, in single quotes, as a
/// pane's command runs it: `sh -c '<script>'`.
pub fn sh_c(script: &str) -> String {
    assert!(
        !script.contains('\''),
        "a script for sh -c here holds no single quote: {script}"
    );
    format!("sh -c '{script}'")
}

// Programs on a terminal: the jar's program, or a pane's.

/// A loop that echoes each line it reads as `got=LINE`.
const ECHO_LOOP: &str = "while read l; do echo got=$l || exit 1; done";

/// Echoes each line it reads as `got=LINE`, until its input ends or a
/// write fails.
pub fn echoes_lines() -> String {
    capped(ECHO_LOOP)
}

/// [`echoes_lines`], the terminal not echoing what's typed.
pub fn echoes_lines_quietly() -> String {
    capped(&format!("stty -echo; {ECHO_LOOP}"))
}

/// [`echoes_lines`], a line `flood` printing 2 MB of `y` lines first.
pub fn echoes_lines_flooding_on_request() -> String {
    capped(
        "while read l; do if [ \"$l\" = flood ]; then yes | head -c 2000000; fi; echo got=$l || exit 1; done",
    )
}

/// [`echoes_lines`], a line `size` printing `size=ROWS COLS` first, the
/// size its terminal has then.
pub fn echoes_lines_and_size() -> String {
    capped(
        "while read l; do if [ \"$l\" = size ]; then echo \"size=$(stty size)\" || exit 1; fi; echo got=$l || exit 1; done",
    )
}

/// Says `ready`, then adds the size its terminal has, `ROWS COLS`, to `log`
/// each time it is told of one (`SIGWINCH`).
pub fn notes_each_size_in(log: &Path) -> String {
    capped(&format!(
        "trap \"stty size >> {}\" WINCH; echo ready || exit 1; while :; do sleep 0.05; done",
        log.display()
    ))
}

/// Looks at its size on each turn, which it counts in `beats`, and draws only
/// at a new one: makes `read`, waits for `go`, draws four rows as wide as that
/// (`row0` to `row3`), makes `drawn` and waits for `on`, all in `dir`. Not a
/// `SIGWINCH` trap: a shell may take a second one within the first.
pub fn draws_only_at_a_new_size(dir: &Path) -> String {
    capped(&format!(
        "had=$(stty size); echo x > {at}/ready || exit 1; while :; do now=$(stty size); \
         if [ \"$now\" != \"$had\" ]; then had=$now; echo x > {at}/read || exit 1; {go}; \
         printf \"\\033[?1049h\\033[2J\\033[H\" || exit 1; \
         for row in 0 1 2 3; do printf \"%-${{now#* }}s\" row$row || exit 1; done; \
         echo x > {at}/drawn || exit 1; {on}; fi; \
         echo x >> {at}/beats || exit 1; sleep 0.02; done",
        at = dir.display(),
        go = held_until(&dir.join("go")),
        on = held_until(&dir.join("on")),
    ))
}

/// Prints `n` bytes of lines of `a`, then [`echoes_lines`].
pub fn prints_lines_then_echoes(n: u64) -> String {
    capped(&format!(
        "yes aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa | head -c {n}; {ECHO_LOOP}"
    ))
}

/// Prints `line0` to `line{n-1}`, one a line, and `END`.
pub fn numbered_lines(n: u32) -> String {
    capped(&format!(
        "i=0; while [ $i -lt {n} ]; do echo line$i || exit 1; i=$((i+1)); done; echo END || exit 1"
    ))
}

/// Prints `LINE-1` to `LINE-{n/2}`, waits for `go` as [`held_until`]
/// does, prints the rest to `LINE-{n}` 5 ms apart, so a test acts while
/// they come, then `DONE-LOOP`, and copies its input nowhere until it ends.
/// Its terminal passes each line on as written, ending in a bare newline
/// (`stty -opost`): a macOS terminal read slowly sometimes sends twice the
/// carriage return it adds before a newline.
pub fn prints_lines_held_halfway(n: u32, go: &Path) -> String {
    capped(&format!(
        "stty -opost; i=0; while [ $i -lt {half} ]; do i=$((i+1)); echo LINE-$i || exit 1; done; {wait}; \
         while [ $i -lt {n} ]; do i=$((i+1)); echo LINE-$i || exit 1; sleep 0.005; done; \
         echo DONE-LOOP || exit 1; exec cat >/dev/null",
        half = n / 2,
        wait = held_until(go),
    ))
}

/// Prints a hundred lines marked `SPYC_FLOOD-` every few milliseconds, the
/// mark spelled apart so its command line doesn't show it.
pub fn floods_marked_lines() -> String {
    capped("F=FLOOD; while :; do seq 100 | sed s/^/SPYC_$F-/ || exit 1; sleep 0.02; done")
}

/// Prints `1,2,…,n,` and `end`.
pub fn counts_to(n: u32) -> String {
    capped(&format!(
        "i=0; while [ $i -lt {n} ]; do i=$((i+1)); printf '%d,' $i || exit 1; done; echo end || exit 1"
    ))
}

/// Prints `n=1`, `n=2`… as fast as the terminal takes them.
pub fn counts_flat_out() -> String {
    capped("i=0; while :; do i=$((i+1)); echo n=$i || exit 1; done")
}

/// Counts in the background, `n=1`, `n=2`… every 5 ms, and
/// [`echoes_lines`], the terminal not echoing what's typed: a lost or
/// repeated byte shows as a broken count.
pub fn counts_and_echoes() -> String {
    capped(&format!(
        "stty -echo; (i=0; while :; do i=$((i+1)); echo n=$i || exit 1; sleep 0.005; done) & {ECHO_LOOP}"
    ))
}

/// Prints `tick` every 0.1 s in the background, and copies what it reads to
/// `out`, the terminal not echoing what's typed.
pub fn ticks_and_copies_to(out: &Path) -> String {
    capped(&format!(
        "stty -echo; (while :; do echo tick || exit 1; sleep 0.1; done) & exec cat > {}",
        out.display()
    ))
}

/// Prints each line written to the FIFO `said` in the background, prints
/// `READY`, and copies what it reads to `out`, the terminal raw and silent.
pub fn says_lines_from_and_copies_to(said: &Path, out: &Path) -> String {
    capped(&format!(
        "stty raw -echo; exec 3<>'{}'; (while IFS= read -r l <&3; do echo \"$l\" || exit 1; done) & \
         echo READY || exit 1; exec cat > '{}'",
        said.display(),
        out.display()
    ))
}

/// Prints `READY`, then `line0` to `line{n-1}`, and copies what it reads
/// to `out`, the terminal raw and silent.
pub fn says_ready_and_lines_then_copies_to(n: u32, out: &Path) -> String {
    capped(&format!(
        "stty raw -echo; echo READY || exit 1; i=0; while [ $i -lt {n} ]; do echo line$i || exit 1; i=$((i+1)); done; exec cat > '{}'",
        out.display()
    ))
}

/// Prints `READY`, reads nothing until `go` exists, prints `n` bytes of lines
/// of `a`, and copies what it reads to `out`, the terminal raw and silent.
pub fn waits_then_prints_and_copies_to(go: &Path, n: u64, out: &Path) -> String {
    capped(&format!(
        "stty raw -echo; echo READY || exit 1; {}; yes aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa | head -c {n}; exec cat > '{}'",
        held_until(go),
        out.display()
    ))
}

/// A pane's command that waits for `go` to exist, runs what it says and reads
/// its input until that ends: what it paints comes once its pane has its size.
pub fn runs_once_written(go: &Path) -> String {
    sh_c(&capped(&format!(
        "{}; . {} || exit 1; exec cat >/dev/null",
        held_until(go),
        go.display()
    )))
}

/// Prints `READY` and reads 500 bytes at most every 20 ms, as a program
/// that works on what it reads does, adding them to `out`, the terminal raw
/// and silent.
pub fn reads_slowly_to(out: &Path) -> String {
    reads_in_steps_to(out, 500, "0.02")
}

/// Prints `READY` and reads `step` bytes at most, then sleeps `rest` seconds,
/// and again, adding what it reads to `out`, the terminal raw and silent.
pub fn reads_in_steps_to(out: &Path, step: u32, rest: &str) -> String {
    capped(&format!(
        "stty raw -echo; echo READY || exit 1; while [ $(dd bs={step} count=1 2>/dev/null | tee -a {} | wc -c) -gt 0 ]; do sleep {rest}; done",
        out.display()
    ))
}

/// Names the terminals it inherited (each descriptor from 3 to 255 that
/// `test -t` finds one) on a `held` line, then ends: #1844's stray, its
/// standard streams no terminal.
pub fn names_the_terminals_it_inherited() -> String {
    "fd=3; held=; while [ $fd -lt 256 ]; do \
     if [ -t $fd ]; then held=\"$held $fd\"; fi; fd=$((fd + 1)); done; \
     if [ -n \"$held\" ]; then echo held$held || exit 1; fi"
        .into()
}

/// Says `held FD` for each of `fds` open in it, then `checked`.
pub fn says_which_it_holds(fds: [i32; 2]) -> String {
    format!(
        "for fd in {} {}; do if [ -e /dev/fd/$fd ]; then echo held $fd || exit 1; fi; done; echo checked || exit 1",
        fds[0], fds[1]
    )
}

/// Ignores the hangup and prints `'0' * 500` lines as fast as the terminal
/// takes them, until `stop` exists; every hundredth round it writes its
/// count of rounds to `rounds` (only every hundredth, so a loaded disk
/// doesn't pace it).
pub fn floods_until(stop: &Path, rounds: &Path) -> String {
    capped(&format!(
        "trap '' HUP; i=0; while [ ! -e {stop} ]; do i=$((i+1)); [ $((i % 100)) -ne 0 ] || echo $i > {rounds} || exit 1; printf '%0500d\\n' 0 || exit 1; done",
        stop = stop.display(),
        rounds = rounds.display()
    ))
}

/// Ignores the hangup and reads its input, dropping it, until the input
/// ends: a kill ends it, or its terminal's end.
pub fn ignores_hangup() -> String {
    capped("trap '' HUP; while read l; do :; done")
}

/// A script that notes, in the directory it was run from, its pid at each start
/// (`pid`), what it was started with (`args.PID`) and each line it reads
/// (`heard.PID`), and ends on `exit`. With `stubborn` there it ignores the
/// hangup and runs on until the directory goes. Run as `claude` it asks for
/// paste marks, as claude does: a paste waits for that.
pub fn notes_its_starts_and_lines() -> String {
    // At a hangup the cap goes at once, or a second of it would be left of the
    // program, its group its own for that.
    const NOTES: &str =
        "trap \"kill -KILL -$!; exit 129\" HUP; d=.; case $0 in (*/*) d=${0%/*};; esac
[ -e \"$d/stubborn\" ] && trap '' HUP
printf '%s\\n' \"$*\" > \"$d/args.$$\" || exit 1
: > \"$d/heard.$$\"
echo $$ >> \"$d/pid\" || exit 1
e=$(printf '\\033') || exit 1
case $0 in (*/claude) printf '\\033[?2004h' || exit 1;; esac
while IFS= read -r l; do
l=${l#\"${e}[201~\"}; l=${l#\"${e}[200~\"}
printf '%s\\n' \"$l\" >> \"$d/heard.$$\" || exit 1
[ \"$l\" = exit ] && { kill -KILL -$!; exit 0; }
done
while [ -e \"$d/stubborn\" ]; do sleep 0.2; done";
    format!("set -m; {CAP_JOB} set +m; {NOTES}")
}

/// Ignores `SIGTERM` and waits for `go` to exist, then prints `bye` and
/// ends.
pub fn ignores_terminate_until(go: &Path) -> String {
    capped(&format!(
        "trap '' TERM; while [ ! -e {go} ]; do [ -t 0 ] || exit 1; sleep 0.05; done; echo bye || exit 1",
        go = go.display()
    ))
}

/// A pane's command that prints `READY` and waits to be asked to end; then it
/// prints 8 MB, more than a host's channel and a terminal hold, writes `out`,
/// and ends with 7.
pub fn prints_much_when_asked_to_end(out: &Path) -> String {
    sh_c(&capped(&format!(
        "trap \"yes | head -c 8000000; echo printed > {} || exit 1; exit 7\" TERM; echo READY || exit 1; \
         while :; do [ -t 0 ] || exit 1; sleep 0.05; done",
        out.display()
    )))
}

/// A pane's command that waits for `go` to exist, prints `n` bytes of `y`
/// lines, and at the hangup prints `bye` and ends, as an agent putting its
/// terminal back prints as it ends.
pub fn prints_much_then_bye_on_hangup(n: u64, go: &Path) -> String {
    sh_c(&capped(&format!(
        "trap \"echo bye || exit 1; exit 0\" HUP; while [ ! -e {go} ]; do [ -t 0 ] || exit 1; sleep 0.05; done; \
         yes | head -c {n}; while [ -t 0 ]; do sleep 0.05; done",
        go = go.display()
    )))
}

/// A pane's command that ends when asked to, leaving a job on its terminal
/// that ignores the ask and the hangup and prints until a write fails or
/// `dir` goes, then writes `dir/unread`.
pub fn leaves_a_job_printing(dir: &Path) -> String {
    let d = dir.display();
    sh_c(&capped(&format!(
        "(trap \"\" TERM; trap \"\" HUP; (while [ -d {d} ]; do printf \"%0500d\\n\" 0 || exit 1; done); \
         echo unread > {d}/unread || exit 1) & wait"
    )))
}

/// Ignores the hangup, prints `hangups-ignored`, and runs on past its
/// terminal's end, until `dir` goes.
pub fn outlives_its_terminal(dir: &Path) -> String {
    capped(&format!(
        "trap '' HUP; echo hangups-ignored || exit 1; {}",
        until_gone(dir)
    ))
}

/// The shell for a pane whose program lets go of its terminal. macOS closes
/// that terminal at once only if nothing in its session has opened
/// `/dev/tty`; if something has, not before the session's leader ends. Its
/// `/bin/sh`, bash 3.2, opens it as it starts, and dash doesn't.
pub const LETS_GO_SHELL: &str = if cfg!(target_os = "macos") {
    "/bin/dash"
} else {
    "/bin/sh"
};

/// A pane's command that starts a child in its process group, lets go of its
/// terminal, adds its pid and the child's to `dir/let-go` (a line each
/// start), and runs on until `dir` goes. At the hangup it adds its pid to
/// `dir/asked` and ends with 0; a `deaf` one ignores it, as its child does.
/// The pane's own shell is to be [`LETS_GO_SHELL`], so its terminal closes.
pub fn drops_its_terminal(dir: &Path, deaf: bool) -> String {
    lets_go(dir, deaf, "", "HUP")
}

/// [`drops_its_terminal`], `/dev/tty` opened first: on macOS its terminal
/// stays open while it runs. What it does at the hangup it does at the ask to
/// end too.
pub fn drops_a_terminal_that_stays_open(dir: &Path, deaf: bool) -> String {
    lets_go(dir, deaf, ": </dev/tty || exit 1; ", "HUP TERM")
}

fn lets_go(dir: &Path, deaf: bool, first: &str, asks: &str) -> String {
    let (d, gone) = (dir.display(), until_gone(dir));
    let at_hangup = if deaf {
        String::new()
    } else {
        format!("echo $$ >> {d}/asked || exit 1; exit 0")
    };
    let script = capped(&format!(
        "{first}trap \"{at_hangup}\" {asks}; ({gone}) </dev/null >/dev/null 2>&1 & c=$!; \
         exec </dev/null >/dev/null 2>&1; echo $$ $c >> {d}/let-go || exit 1; {gone}"
    ));
    sh_c(&script).replacen("sh", LETS_GO_SHELL, 1)
}

/// A pane's command that ignores the hangup, notes its pid in `pid` (a
/// line each start), and runs on past its terminal's end as
/// `tail -f /dev/null`, the name a test sees it by, until a job it leaves
/// behind sees `dir` gone and ends it.
pub fn outlives_its_terminal_noting_pid(pid: &Path, dir: &Path) -> String {
    sh_c(&capped(&format!(
        "trap \"\" HUP; echo $$ >> {} || exit 1; ({}; kill $$) & exec tail -f /dev/null",
        pid.display(),
        until_gone(dir)
    )))
}

/// A pane's command that ignores the hangup and starts a child (`sh`)
/// that starts a grandchild (`sleep`), all in its group: it notes the
/// child's pid in `dir/child` and the grandchild's in `dir/grandchild`,
/// then its own in `dir/pid` (a line each start), and runs on past its
/// terminal's end as `tail -f /dev/null` until a job it leaves behind sees
/// `dir` gone and ends it. The child sees `dir` gone too, and ends its
/// grandchild and itself, so each goes by pid, whether or not `dir` lasted
/// until the notes were made.
pub fn outlives_its_terminal_with_a_family(dir: &Path) -> String {
    let d = dir.display();
    sh_c(&capped(&format!(
        "trap \"\" HUP; sh -c \"echo \\$\\$ > {d}/child || exit 1; sleep 600 & g=\\$!; (echo \\$g > {d}/grandchild || exit 1); {gone_in_child}; kill \\$g\" & n=0; while [ ! -s {d}/grandchild ] && [ -d {d} ] && [ $n -lt {looks} ]; do n=$((n+1)); sleep 0.05; done; echo $$ >> {d}/pid || exit 1; ({gone}; kill $$) & exec tail -f /dev/null",
        looks = looks(20),
        gone = until_gone(dir),
        gone_in_child = until_gone(dir).replace('$', "\\$")
    )))
}

/// A pane's command whose program calls itself `name`, as any process can,
/// so its command line starts with `name`: it ignores the hangup, notes its
/// pid in `pid` and runs on past its terminal's end until `dir` goes. bash
/// takes the name, through `exec -a`: a multi-call binary (coreutils,
/// busybox) runs by the name it is given, and has none called `name`.
pub fn calls_itself(name: &str, pid: &Path, dir: &Path) -> String {
    let script = capped(&format!(
        "trap \"\" HUP; echo $$ >> {} || exit 1; {}",
        pid.display(),
        until_gone(dir)
    ));
    assert!(
        !name.contains('\'') && !script.contains('\''),
        "a name and script here hold no single quote: {name} {script}"
    );
    format!("bash -c 'exec -a \"$0\" bash -c \"$1\"' '{name}' '{script}'")
}

/// A wait until `dir` goes, or the cap: looks 0.1 s apart.
fn until_gone(dir: &Path) -> String {
    each_look_until_gone(dir, "")
}

/// [`until_gone`], with `then` run at each look, before its sleep.
fn each_look_until_gone(dir: &Path, then: &str) -> String {
    format!(
        "n=0; while [ -d {dir} ] && [ $n -lt {looks} ]; do n=$((n+1)); {then}sleep 0.1; done",
        dir = dir.display(),
        looks = looks(10)
    )
}

/// Starts a job in a process group of its own, which holds the terminal
/// until its end or the cap, prints the job's pid as `bg=PID`, then ends
/// with 3.
pub fn leaves_a_job_on_its_terminal() -> String {
    format!(
        "set -m; sh -c 'n=0; while [ $n -lt {looks} ] && [ -t 0 ]; do n=$((n+1)); sleep 1; done' & echo \"bg=$!\" || exit 1; exit 3",
        looks = looks(1)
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

/// Prints `ready-mark`, waits for `go` to exist, prints
/// `while-stopped-mark`, then copies its input to its output.
pub fn marks_then_waits_for(go: &Path) -> String {
    capped(&format!(
        "printf ready-mark || exit 1; while [ ! -e {go} ]; do [ -t 0 ] || exit 1; sleep 0.1; done; printf while-stopped-mark || exit 1; exec cat",
        go = go.display()
    ))
}

/// A pane's command: prints `ready`, then each second looks for `go` in
/// its directory, printing `back` and removing it when it's there.
pub fn ticks_until_told() -> String {
    sh_c(&capped(
        "printf ready || exit 1; while [ -t 0 ]; do sleep 1; if [ -e go ]; then printf back || exit 1; rm go; fi; done",
    ))
}

/// A pane's command that makes the FIFO `<pid>` under `pokes`, notes its
/// pid and directory in `starts` (a line each start), then adds each line
/// written to the FIFO to `pokes/<pid>.heard`: an answer shows it still runs.
pub fn answers_pokes_at(pokes: &Path, starts: &Path) -> String {
    sh_c(&capped(&format!(
        "mkfifo {p}/$$ || exit 1; echo $$ $(pwd -P) >> {s} || exit 1; \
         while :; do if read l < {p}/$$; then echo $l >> {p}/$$.heard || exit 1; fi; done",
        p = pokes.display(),
        s = starts.display()
    )))
}

/// The line typed into a shell tab that runs the fake agent at `agent` in
/// the foreground until `^C`. It draws a dot a second, as an agent's screen
/// draws: a tab looks at its foreground only after output. Bash runs the
/// loop itself rather than replacing itself with `sleep`, which would rename
/// the process. It traps `^C` and waits for its `sleep` with `wait`, which a
/// trapped signal ends at once; a `sleep` in the foreground holds the trap
/// back until it ends. Three macOS CI runs lost a `^C` with a foreground
/// `sleep`; why isn't shown (#1995).
pub fn dots_until_interrupted(agent: &Path) -> String {
    format!(
        "{} -c '{}'\r",
        agent.display(),
        capped("trap \"exit 130\" INT; while :; do printf . || exit 1; sleep 1 & wait $!; done")
    )
}

/// A script run as `sh FILE`: an agent slow to start. Its pid goes to
/// `dir/pid`; it shows what is typed, and drops each Enter, noted in
/// `dir/dropped`, until `dir/ready` is there. A line entered after goes to
/// `dir/sent`, and the screen is cleared.
pub fn drops_enter_until_ready(dir: &Path) -> String {
    let d = dir.display();
    format!(
        "{CAP_JOB}\nstty raw -echo\necho $$ >> {d}/pid || exit 1\nline=\n\
         while c=$(dd bs=1 count=1 2>/dev/null | od -An -to1 | tr -d ' \\n'); [ -n \"$c\" ]; do\n\
         if [ \"$c\" != 015 ]; then t=$(printf \"\\\\$c\") || exit 1; line=\"$line$t\"; printf '%s' \"$t\" || exit 1\n\
         elif [ -e {d}/ready ]; then echo \"$line\" >> {d}/sent || exit 1; line=; printf '\\033[2J\\033[H> ' || exit 1\n\
         else echo >> {d}/dropped || exit 1; fi\n\
         done\n"
    )
}

/// A script run as `sh FILE`: prints its size on each `SIGWINCH`, prints
/// `ready`, waits for `go`, prints 6 MB of `x` and `flooded`, then waits on.
/// As an ncurses program does, it takes its size from `LINES` and `COLUMNS`
/// when it was started with them, before its terminal's.
pub fn repaints_on_resize_after(go: &Path) -> String {
    format!(
        "given=${{LINES:+$LINES ${{COLUMNS-}}}}\n\
         {CAP_JOB}\n\
         trap 'if [ \"$given\" ]; then echo \"$given\" || exit 1; else stty size; fi' WINCH\n\
         printf 'ready\\n' || exit 1\n\
         while [ ! -e {go} ]; do [ -t 0 ] || exit 1; sleep 0.05; done\n\
         head -c 6000000 /dev/zero | tr '\\0' x\n\
         printf '\\nflooded\\n' || exit 1\n\
         while [ -t 0 ]; do sleep 0.05; done\n",
        go = go.display()
    )
}

// Stand-ins a jar is started through, and their parts: not on a terminal,
// each gives up once its test's directory goes, or its test's process, and
// at its cap. One that goes on to run the real jar ends its cap first.

/// A `case` arm's wait for `go` to exist, given up once `go`'s directory
/// or the test process has gone, or at the cap: a step held until the test
/// lets it go.
pub fn held_until(go: &Path) -> String {
    format!(
        "n=0; while [ $n -lt {looks} ] && [ -d {dir} ] && kill -0 {test} 2>/dev/null && [ ! -e {go} ]; do n=$((n+1)); sleep 0.05; done",
        looks = looks(20),
        dir = go.parent().expect("a directory").display(),
        test = std::process::id(),
        go = go.display()
    )
}

/// A program on a remote test host's `PATH` in place of a system one
/// (`tests/common/ssh_host.rs`): capped, it runs `before`, a shell line given the
/// program's input and output, touches `began`, waits for `go` as
/// [`gated_jar`] does, and fails, as the step it stood in for.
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

/// A `spyc-jar` that touches `began` (when given) and runs `jar` once `go`
/// exists, giving up once `go`'s directory or the test process has gone.
pub fn gated_jar(began: Option<&Path>, go: &Path, jar: &Path) -> String {
    format!(
        "#!/bin/sh\n{began}{CAP_JOB}\nwhile [ ! -e '{go}' ]; do [ -d '{dir}' ] && kill -0 {test} 2>/dev/null || exit 1; sleep 0.05; done\nkill $! 2>/dev/null\nexec '{jar}' \"$@\"\n",
        began = began.map_or_default(|b| format!(": > '{}'\n", b.display())),
        go = go.display(),
        dir = go.parent().expect("a directory").display(),
        test = std::process::id(),
        jar = jar.display(),
    )
}

/// A `spyc-jar` that runs `jar` once `gate` has gone, stopping before a signal
/// once the FIFO for it is beside `gate` (`SPYC_JAR_PAUSE`).
pub fn jar_held_by(gate: &Path, jar: &Path) -> String {
    format!(
        "#!/bin/sh\n{CAP_JOB}\nwhile [ -e '{gate}' ]; do [ -d '{dir}' ] && kill -0 {test} 2>/dev/null || exit 1; sleep 0.01; done\nkill $! 2>/dev/null\nSPYC_JAR_PAUSE=signal-looked SPYC_JAR_PAUSE_DIR='{dir}' exec '{jar}' \"$@\"\n",
        gate = gate.display(),
        dir = gate.parent().expect("a directory").display(),
        test = std::process::id(),
        jar = jar.display(),
    )
}

/// A `spyc-jar` whose process outlives the jar it runs, as a killed jar's
/// process can outlive its connections and its lock: it runs `jar` as its
/// child, then stays until `told` exists and two seconds more, or until
/// `told`'s directory or the test process has gone, or its cap.
pub fn jar_outliving_its_end(told: &Path, jar: &Path) -> String {
    format!(
        "#!/bin/sh\n'{jar}' \"$@\"\nn=0; while [ $n -lt {looks} ] && [ -d '{dir}' ] && kill -0 {test} 2>/dev/null && [ ! -e '{told}' ]; do n=$((n+1)); sleep 0.05; done\nn=0; while [ $n -lt 40 ] && [ -d '{dir}' ] && kill -0 {test} 2>/dev/null; do n=$((n+1)); sleep 0.05; done\n",
        jar = jar.display(),
        looks = looks(20),
        dir = told.parent().expect("a directory").display(),
        test = std::process::id(),
        told = told.display(),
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

/// A `spyc-jar` that runs `jar` for anything but a start (`--wire`); a
/// start notes its pid in `waiting`, which appears with the pid in it, and
/// waits for `go`, giving up once `root` or the test process has gone.
pub fn jar_starting_on_go(waiting: &Path, go: &Path, root: &Path, jar: &Path) -> String {
    format!(
        "#!/bin/sh\ncase \"$1\" in --wire) ;; *) exec '{jar}' \"$@\";; esac\n{CAP_JOB}\necho $$ > '{waiting}.new' && mv '{waiting}.new' '{waiting}' || exit 1\nwhile [ ! -e '{go}' ]; do [ -d '{root}' ] && kill -0 {test} 2>/dev/null || exit 1; sleep 0.05; done\nkill $! 2>/dev/null\nexec '{jar}' \"$@\"\n",
        jar = jar.display(),
        waiting = waiting.display(),
        go = go.display(),
        root = root.display(),
        test = std::process::id(),
    )
}

/// A `spyc-jar` that runs `jar` for anything but a start (`--wire`); each
/// start adds its pid to `began` and waits for `go-N` beside it, N its
/// start's number from 1. `run` there runs `jar`; `orphan` starts
/// `program` in the background and holds the start, never answering. A
/// start gives up once `began`'s directory or the test process has gone.
pub fn jar_numbering_its_starts(began: &Path, program: &str, jar: &Path) -> String {
    format!(
        "#!/bin/sh\ncase \" $* \" in *\" --wire \"*) ;; *) exec '{jar}' \"$@\";; esac\n{CAP_JOB}\necho $$ >> '{began}' || exit 1\nn=$(wc -l < '{began}' | tr -d ' ')\nwhile [ ! -e '{dir}/go-'$n ]; do [ -d '{dir}' ] && kill -0 {test} 2>/dev/null || exit 1; sleep 0.05; done\ncase $(cat '{dir}/go-'$n) in orphan) {program} & exec tail -f /dev/null;; esac\nkill $! 2>/dev/null\nexec '{jar}' \"$@\"\n",
        jar = jar.display(),
        began = began.display(),
        dir = began.parent().expect("a directory").display(),
        test = std::process::id(),
    )
}

/// A `spyc-jar` that runs `jar`. A start (`--wire`) made while `told`
/// exists removes it and waits until the spyc that started it has saved its
/// session (a session file in `sessions` names a pid, or its debug log in
/// `logs` says its autosave was held), then stops that spyc, noting its pid
/// in `stopped`. It gives up once `logs` or the test process has gone.
pub fn jar_stopping_its_spyc_once_saved(
    told: &Path,
    sessions: &Path,
    logs: &Path,
    stopped: &Path,
    jar: &Path,
) -> String {
    format!(
        "#!/bin/sh\ncase \"$1\" in --wire) ;; *) exec '{jar}' \"$@\";; esac\nif [ -e '{told}' ]; then\n {CAP_JOB}\n rm -f '{told}'\n until grep -qsE '^  \"pid\": [0-9]' '{sessions}'/*.json || grep -qs 'autosave held' '{logs}'/spyc-debug-*.log; do\n  [ -d '{logs}' ] && kill -0 {test} 2>/dev/null || exit 1; sleep 0.1\n done\n echo $PPID > '{stopped}' || exit 1; kill -STOP $PPID\n kill $! 2>/dev/null\nfi\nexec '{jar}' \"$@\"\n",
        jar = jar.display(),
        told = told.display(),
        stopped = stopped.display(),
        sessions = sessions.display(),
        logs = logs.display(),
        test = std::process::id(),
    )
}

/// The start of a `spyc` stand-in for an upgrade: asked its version, which
/// `:upgrade` does before it goes to it, it answers with a newer one and
/// ends, noting nothing: the run it notes is the upgrade's.
pub const SAYS_ITS_VERSION: &str =
    "#!/bin/sh\ncase \"$*\" in --version) echo 'spyc 99.0.0 (0123abc)' || exit 1; exit 0 ;; esac\n";

/// A `spyc` stand-in for an upgrade ([`SAYS_ITS_VERSION`]): an argument but
/// `-r` is refused, `refused ARG` written to `said` and 2 its exit; else it
/// writes `ran PID told VALUE` there, `VALUE` its `SPYC_UPGRADED_IN_PLACE`.
/// It ends at once, so needs no cap of its own.
pub fn spyc_refusing_all_but_restore(said: &Path) -> String {
    format!(
        "{SAYS_ITS_VERSION}\
         for a in \"$@\"; do\n\
         case \"$a\" in -r) ;; *) echo \"refused $a\" > {said} || exit 1; exit 2 ;; esac\n\
         done\n\
         echo \"ran $$ told ${{SPYC_UPGRADED_IN_PLACE-}}\" > {said} || exit 1\n",
        said = said.display()
    )
}

/// How a program of [`catalog`] ends once its terminal has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ends {
    /// Soon after its terminal.
    WithItsTerminal,
    /// Once its test's directory goes.
    WithItsDirectory,
}

/// One program of [`catalog`]: its name here, its script, how it ends.
pub struct Program {
    pub name: &'static str,
    pub script: String,
    pub ends: Ends,
}

/// An entry of the [`catalog`] that ends soon after its terminal.
fn term(name: &'static str, script: String) -> Program {
    let ends = Ends::WithItsTerminal;
    Program { name, script, ends }
}

/// One that ends once its test's directory goes.
fn outlasts(name: &'static str, script: String) -> Program {
    let ends = Ends::WithItsDirectory;
    Program { name, script, ends }
}

/// Every program and stand-in here, by name, its paths under `dir` (`go`
/// and `stop` never made), its script as `sh -c` runs it: a pane's command
/// is a command line, `sh -c` and all, which `sh -c` runs too.
pub fn catalog(dir: &Path) -> Vec<Program> {
    let (go, stop, file) = (dir.join("go"), dir.join("stop"), dir.join("file"));
    let mut all = vec![
        term("echoes_lines", echoes_lines()),
        term("echoes_lines_quietly", echoes_lines_quietly()),
        term(
            "echoes_lines_flooding_on_request",
            echoes_lines_flooding_on_request(),
        ),
        term(
            "prints_lines_then_echoes",
            prints_lines_then_echoes(1_000_000),
        ),
        term("numbered_lines", numbered_lines(20_000)),
        outlasts(
            "prints_lines_held_halfway",
            prints_lines_held_halfway(2000, &go),
        ),
        term("echoes_lines_and_size", echoes_lines_and_size()),
        term("notes_each_size_in", notes_each_size_in(&file)),
        term("draws_only_at_a_new_size", draws_only_at_a_new_size(dir)),
        term("counts_to", counts_to(3000)),
        term("counts_flat_out", counts_flat_out()),
        term("counts_and_echoes", counts_and_echoes()),
        term("ticks_and_copies_to", ticks_and_copies_to(&file)),
        term(
            "says_lines_from_and_copies_to",
            says_lines_from_and_copies_to(&dir.join("said"), &file),
        ),
        term(
            "says_ready_and_lines_then_copies_to",
            says_ready_and_lines_then_copies_to(200, &file),
        ),
        term("reads_slowly_to", reads_slowly_to(&file)),
        term("reads_in_steps_to", reads_in_steps_to(&file, 4096, "0.2")),
        term(
            "names_the_terminals_it_inherited",
            names_the_terminals_it_inherited(),
        ),
        term("says_which_it_holds", says_which_it_holds([3, 4])),
        term("floods_until", floods_until(&stop, &file)),
        term("floods_marked_lines", floods_marked_lines()),
        term("ignores_hangup", ignores_hangup()),
        outlasts("outlives_its_terminal", outlives_its_terminal(dir)),
        outlasts(
            "outlives_its_terminal_noting_pid",
            outlives_its_terminal_noting_pid(&file, dir),
        ),
        outlasts(
            "outlives_its_terminal_with_a_family",
            outlives_its_terminal_with_a_family(dir),
        ),
        outlasts(
            "calls_itself",
            calls_itself("\u{202e}kill -9 -1", &file, dir),
        ),
        term("ticks_until_told", ticks_until_told()),
        term("answers_pokes_at", answers_pokes_at(dir, &file)),
        // Typed into a shell, its line ends in the `\r` that enters it.
        term(
            "dots_until_interrupted",
            dots_until_interrupted(Path::new("sh"))
                .trim_end()
                .to_string(),
        ),
        term("repaints_on_resize_after", repaints_on_resize_after(&go)),
    ];
    all.push(outlasts("held_until", held_until(&go)));
    all.extend(waiting_for_go(dir));
    all.extend(asked_to_end(dir));
    all.extend(letting_go(dir));
    all.extend(leaving_a_job(dir));
    all.extend(jars(dir));
    all.push(term(
        "spyc_refusing_all_but_restore",
        spyc_refusing_all_but_restore(&file),
    ));
    all
}

/// The [`catalog`]'s programs that hold off until `go` exists.
fn waiting_for_go(dir: &Path) -> Vec<Program> {
    let go = dir.join("go");
    let copies = waits_then_prints_and_copies_to(&go, 1000, &dir.join("file"));
    vec![
        term("marks_then_waits_for", marks_then_waits_for(&go)),
        term("runs_once_written", runs_once_written(&go)),
        term("waits_then_prints_and_copies_to", copies),
        term("drops_enter_until_ready", drops_enter_until_ready(dir)),
    ]
}

/// The [`catalog`]'s programs that a test asks to end.
fn asked_to_end(dir: &Path) -> Vec<Program> {
    let ignores = ignores_terminate_until(&dir.join("go"));
    let much = prints_much_when_asked_to_end(&dir.join("file"));
    let bye = prints_much_then_bye_on_hangup(3_000_000, &dir.join("go"));
    vec![
        term("prints_much_then_bye_on_hangup", bye),
        term("ignores_terminate_until", ignores),
        term("prints_much_when_asked_to_end", much),
        term("notes_its_starts_and_lines", notes_its_starts_and_lines()),
        term("leaves_a_job_printing", leaves_a_job_printing(dir)),
    ]
}

/// The [`catalog`]'s programs that let go of their terminal.
fn letting_go(dir: &Path) -> Vec<Program> {
    let open = drops_a_terminal_that_stays_open(dir, true);
    vec![
        outlasts("drops_its_terminal", drops_its_terminal(dir, true)),
        outlasts("drops_a_terminal_that_stays_open", open),
    ]
}

/// The [`catalog`]'s programs that end and leave a job running, their
/// paths under `dir` as the catalogue's.
fn leaving_a_job(dir: &Path) -> Vec<Program> {
    vec![
        term(
            "leaves_a_job_on_its_terminal",
            leaves_a_job_on_its_terminal(),
        ),
        outlasts("leaves_a_job_in_its_group", leaves_a_job_in_its_group(dir)),
        outlasts(
            "writes_a_variable_leaving_a_job",
            writes_a_variable_leaving_a_job("SPYC_CATALOG_SEEN", &dir.join("file"), dir),
        ),
    ]
}

/// The [`catalog`]'s stand-ins for `spyc-jar` and `ssh`, each running
/// `/bin/true` as its own, their paths under `dir` as the catalogue's.
fn jars(dir: &Path) -> Vec<Program> {
    let (go, stop, file) = (dir.join("go"), dir.join("stop"), dir.join("file"));
    let jar = Path::new("/bin/true");
    vec![
        outlasts("gated_jar", gated_jar(Some(&file), &go, jar)),
        outlasts("jar_held_by", jar_held_by(&file, jar)),
        outlasts(
            "far_side_held",
            far_side_held(&file, &go, "head -c 16 >/dev/null || exit 1"),
        ),
        outlasts("jar_outliving_its_end", jar_outliving_its_end(&go, jar)),
        outlasts(
            "jar_starting_on_go",
            jar_starting_on_go(&file, &go, dir, jar),
        ),
        outlasts(
            "jar_numbering_its_starts",
            jar_numbering_its_starts(&file, "true", jar),
        ),
        outlasts(
            "jar_stopping_its_spyc_once_saved",
            jar_stopping_its_spyc_once_saved(&file, dir, dir, &stop, jar),
        ),
        outlasts(
            "ssh_holding_a_start",
            ssh_holding_a_start(&dir.join("held"), &go, jar),
        ),
        outlasts("ssh_answering_on_go", ssh_answering_on_go(&file, &go, jar)),
        outlasts(
            "ssh_silent_while",
            ssh_silent_while(&file, &dir.join("asked"), jar),
        ),
    ]
}
