//! The programs a test runs in a jar or a pane, and the stand-ins it starts
//! a jar through, each named here so each is known to end when its terminal
//! does. A test's process can die without a drop running, its jar can be
//! killed, and a program left on a dead terminal must still end: on macOS
//! `/bin/sh` is bash 3.2, which keeps each failed `printf` in its buffer, so
//! a loop printing to a dead terminal grows without end.
//!
//! Every program here keeps to three rules:
//!
//! - it ends when a read or a write fails, as both do on a dead terminal: a
//!   loop's every write is followed by `|| exit 1`, and a loop that reads
//!   ends at its input's end;
//! - it never waits busily: a wait for a file sleeps between looks, and one
//!   for input blocks on the read;
//! - one that ignores the hangup a dead terminal sends ends on a failed read
//!   or write too, never on a look at its terminal alone (`[ -t 0 ]`), which
//!   macOS passes while the terminal's session leader lives; unless
//!   outliving its terminal is its point: then it ends once its test's
//!   directory goes, and within five minutes whatever happens.
//!
//! [`catalog`] lists every one; `tests/jar_process/programs.rs` runs each on
//! a terminal whose other end is closed and holds it to that. One file for
//! every test crate, as `crate::patience` is: the library's tests reach it as
//! `crate::test_programs`, an integration test includes it with
//! `#[path = "../src/test_programs.rs"] mod test_programs;`.
//! `test_program_guard` keeps shell loops out of tests anywhere else.
#![allow(
    dead_code,
    reason = "each test crate that includes this file uses only part of it"
)]

use std::path::Path;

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

/// Copies its input to its output until its input ends.
pub fn cat() -> String {
    "cat".into()
}

/// [`cat`], the shell replaced by it.
pub fn exec_cat() -> String {
    "exec cat".into()
}

/// Sleeps until its hangup, or 1000 s.
pub fn sleeps() -> String {
    "sleep 1000".into()
}

/// Is `sleep` until its hangup, or 100 s.
pub fn exec_sleeps() -> String {
    "exec sleep 100".into()
}

/// Ends at once with `code`.
pub fn exits(code: i32) -> String {
    format!("exit {code}")
}

/// Prints `text` and ends.
pub fn says(text: &str) -> String {
    format!("echo {text}")
}

/// Prints `text` and ends with `code`.
pub fn says_then_exits(text: &str, code: i32) -> String {
    format!("echo {text}; exit {code}")
}

/// Sleeps `secs`, then prints `text` and ends with `code`.
pub fn sleeps_then_exits(secs: u32, text: &str, code: i32) -> String {
    format!("sleep {secs}; echo {text}; exit {code}")
}

/// Prints `text`, then sleeps until its hangup, or 1000 s.
pub fn says_then_sleeps(text: &str) -> String {
    format!("echo {text}; sleep 1000")
}

/// Prints `text`, then is `sleep` until its hangup, or 100 s.
pub fn says_then_waits(text: &str) -> String {
    format!("echo {text}; exec sleep 100")
}

/// Prints `text`, then is `sleep` until its hangup, or 100000 s: a program
/// that does nothing for as long as a test looks.
pub fn says_then_idles(text: &str) -> String {
    format!("echo {text}; exec sleep 100000")
}

/// Ends itself with `SIGTERM`.
pub fn kills_itself() -> String {
    "kill -TERM $$".into()
}

/// Prints `n` bytes of `c` (`head` and `tr` end at a failed write), then a
/// line `END`.
pub fn prints(n: u64, c: char) -> String {
    format!("head -c {n} /dev/zero | tr '\\000' {c}; echo; echo END")
}

/// [`prints`], then sleeps `secs`.
pub fn prints_then_sleeps(n: u64, c: char, secs: u32) -> String {
    format!("{}; sleep {secs}", prints(n, c))
}

/// Waits for a line (or its input's end), then [`prints`].
pub fn on_go_prints(n: u64, c: char) -> String {
    format!("read go; {}", prints(n, c))
}

/// Waits for a line, then prints `n` bytes of lines `line-aaa…` and `END`.
pub fn on_go_prints_lines(n: u64) -> String {
    format!(
        "read go; yes line-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa | head -c {n}; echo; echo END"
    )
}

/// Prints `n` bytes of `a` with no newline, then [`exec_cat`].
pub fn prints_a_run_then_cats(n: u64) -> String {
    format!("yes aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa | tr -d '\\n' | head -c {n}; exec cat")
}

/// Prints `n` bytes of `a`, then [`cat`].
pub fn prints_then_cats(n: u64) -> String {
    format!("head -c {n} /dev/zero | tr '\\0' a; cat")
}

/// Prints `n` bytes of lines of `a`, then [`echoes_lines`].
pub fn prints_lines_then_echoes(n: u64) -> String {
    format!(
        "yes aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa | head -c {n}; {}",
        echoes_lines()
    )
}

/// Echoes each line it reads as `got=LINE`, until its input ends or a
/// write fails.
pub fn echoes_lines() -> String {
    "while read l; do echo got=$l || exit 1; done".into()
}

/// [`echoes_lines`], the terminal not echoing what's typed.
pub fn echoes_lines_quietly() -> String {
    format!("stty -echo; {}", echoes_lines())
}

/// [`echoes_lines`], a line `flood` printing 2 MB of `y` lines first.
pub fn echoes_lines_flooding_on_request() -> String {
    "while read l; do if [ \"$l\" = flood ]; then yes | head -c 2000000; fi; echo got=$l || exit 1; done".into()
}

/// Prints `line0` to `line{n-1}`, one a line, and `END`.
pub fn numbered_lines(n: u32) -> String {
    format!("i=0; while [ $i -lt {n} ]; do echo line$i || exit 1; i=$((i+1)); done; echo END")
}

/// Prints `1,2,…,n,` and `end`.
pub fn counts_to(n: u32) -> String {
    format!("i=0; while [ $i -lt {n} ]; do i=$((i+1)); printf '%d,' $i || exit 1; done; echo end")
}

/// Prints `n=1`, `n=2`… as fast as the terminal takes them.
pub fn counts_flat_out() -> String {
    "i=0; while :; do i=$((i+1)); echo n=$i || exit 1; done".into()
}

/// Counts in the background, `n=1`, `n=2`… every 5 ms, and
/// [`echoes_lines`], the terminal not echoing what's typed: a lost or
/// repeated byte shows as a broken count.
pub fn counts_and_echoes() -> String {
    format!(
        "stty -echo; (i=0; while :; do i=$((i+1)); echo n=$i || exit 1; sleep 0.005; done) & {}",
        echoes_lines()
    )
}

/// Prints `tick` every 0.1 s in the background, and copies what it reads to
/// `out`, the terminal not echoing what's typed.
pub fn ticks_and_copies_to(out: &Path) -> String {
    format!(
        "stty -echo; (while :; do echo tick || exit 1; sleep 0.1; done) & exec cat > {}",
        out.display()
    )
}

/// Prints each line written to the FIFO `said` in the background, prints
/// `READY`, and copies what it reads to `out`, the terminal raw and silent.
pub fn says_lines_from_and_copies_to(said: &Path, out: &Path) -> String {
    format!(
        "stty raw -echo; exec 3<>'{}'; (while IFS= read -r l <&3; do echo \"$l\" || exit 1; done) & \
         echo READY; exec cat > '{}'",
        said.display(),
        out.display()
    )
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
    format!(
        "trap '' HUP; i=0; while [ ! -e {stop} ]; do i=$((i+1)); [ $((i % 100)) -ne 0 ] || echo $i > {rounds}; printf '%0500d\\n' 0 || exit 1; done",
        stop = stop.display(),
        rounds = rounds.display()
    )
}

/// Ignores the hangup and reads its input, dropping it, until the input
/// ends: a kill ends it, or its terminal's end.
pub fn ignores_hangup() -> String {
    "trap '' HUP; while read l; do :; done".into()
}

/// Ignores `SIGTERM` and waits for `go` to exist, then prints `bye` and
/// ends.
pub fn ignores_terminate_until(go: &Path) -> String {
    format!(
        "trap '' TERM; while [ ! -e {go} ]; do [ -t 0 ] || exit 1; sleep 0.05; done; echo bye",
        go = go.display()
    )
}

/// Ignores the hangup, prints `hangups-ignored`, and runs on past its
/// terminal's end, until `dir` goes.
pub fn outlives_its_terminal(dir: &Path) -> String {
    format!("trap '' HUP; echo hangups-ignored; {}", until_gone(dir))
}

/// A pane's command that ignores the hangup, notes its pid in `pid` (a
/// line each start), and runs on past its terminal's end as
/// `tail -f /dev/null`, the name a test sees it by, until a job it leaves
/// behind sees `dir` gone and ends it.
pub fn outlives_its_terminal_noting_pid(pid: &Path, dir: &Path) -> String {
    sh_c(&format!(
        "trap \"\" HUP; echo $$ >> {}; ({}; kill $$) & exec tail -f /dev/null",
        pid.display(),
        until_gone(dir)
    ))
}

/// A wait until `dir` goes, or five minutes: 3000 looks 0.1 s apart.
fn until_gone(dir: &Path) -> String {
    format!(
        "n=0; while [ -d {dir} ] && [ $n -lt 3000 ]; do n=$((n+1)); sleep 0.1; done",
        dir = dir.display()
    )
}

/// Starts a job in a process group of its own, which holds the terminal
/// until its end, prints the job's pid as `bg=PID`, then ends with 3.
pub fn leaves_a_job_on_its_terminal() -> String {
    "set -m; sh -c \"while [ -t 0 ]; do sleep 1; done\" & echo \"bg=$!\"; exit 3".into()
}

/// Waits for a line, prints its terminal's size, then sleeps a second.
pub fn on_go_says_its_size() -> String {
    "read go; stty size; sleep 1".into()
}

/// Prints the socket of the jar it runs in as `sock=PATH.`, then
/// [`exec_cat`].
pub fn names_its_jar_then_cats() -> String {
    "echo \"sock=$SPYC_JAR_SOCKET.\"; exec cat".into()
}

/// Turns the terminal raw and silent, prints `READY`, then is `sleep`.
pub fn raw_ready_then_sleeps() -> String {
    "stty raw -echo; echo READY; exec sleep 1000".into()
}

/// Turns the terminal raw and silent, prints `READY`, then copies what it
/// reads to `out`.
pub fn raw_ready_then_copies_to(out: &Path) -> String {
    format!("stty raw -echo; echo READY; exec cat > {}", out.display())
}

/// Turns the terminal raw and silent, then [`exec_cat`].
pub fn raw_cat() -> String {
    "stty raw -echo; exec cat".into()
}

/// Turns the terminal raw and silent, asks it three questions (`DA1`, the
/// cursor's place, the background colour), then [`exec_cat`].
pub fn raw_queries_then_cats() -> String {
    "stty raw -echo; printf '\\033[c\\033[6n\\033]11;?\\007'; exec cat".into()
}

/// Touches `mark` and ends.
pub fn marks(mark: &Path) -> String {
    format!("touch {}", mark.display())
}

/// Touches `mark`, then [`exec_cat`].
pub fn marks_then_cats(mark: &Path) -> String {
    format!("touch {}; exec cat", mark.display())
}

/// Touches `mark`, prints `first-words`, then [`exec_cat`].
pub fn marks_says_then_cats(mark: &Path) -> String {
    format!("touch {}; printf first-words; exec cat", mark.display())
}

/// Writes its directory to `../where`, then [`exec_cat`].
pub fn notes_where_then_cats() -> String {
    "pwd > ../where; exec cat".into()
}

/// Prints `cwd=DIR`, then is `sleep`.
pub fn says_where_it_runs() -> String {
    "echo \"cwd=$(pwd -P)\"; exec sleep 100".into()
}

/// Prints `started-in-DIR`, then is `sleep`.
pub fn says_where_it_started() -> String {
    "echo started-in-$(pwd -P); exec sleep 100".into()
}

/// Prints the signals it ignores (Linux's `/proc`) and `status-done`, then
/// is `sleep`.
pub fn says_what_it_ignores() -> String {
    "grep SigIgn /proc/self/status; echo status-done; exec sleep 100".into()
}

/// Prints `running`, reads a line `L` with the terminal silent, prints
/// `after-L`, then is `sleep`.
pub fn reads_a_line_then_waits() -> String {
    "stty -echo; echo running; read l; echo after-$l; exec sleep 100".into()
}

/// A job that turns the kitty keyboard flags on, prints `PUSHED PID`, and
/// ends at its next line without turning them off; its shell then prints
/// `BACK PID` and is `sleep`.
pub fn pushes_kitty_flags_in_a_job() -> String {
    "set -m\nsh -c 'printf \"\\033[>1u\"; echo \"PUSHED $$\"; read line; exit 0'\necho \"BACK $$\"\nexec sleep 1000".into()
}

/// Prints `ready-mark`, waits for `go` to exist, prints
/// `while-stopped-mark`, then [`exec_cat`].
pub fn marks_then_waits_for(go: &Path) -> String {
    format!(
        "printf ready-mark; while [ ! -e {go} ]; do [ -t 0 ] || exit 1; sleep 0.1; done; printf while-stopped-mark; exec cat",
        go = go.display()
    )
}

/// A pane's command: prints `ready`, then each second looks for `go` in
/// its directory, printing `back` and removing it when it's there.
pub fn ticks_until_told() -> String {
    sh_c("printf ready; while [ -t 0 ]; do sleep 1; [ -e go ] && printf back && rm go; done")
}

/// The line typed into a shell tab that runs the fake agent at `agent` in
/// the foreground until `^C`. It draws a dot a second, as an agent's screen
/// draws: a tab looks at its foreground only after output. Bash runs the
/// loop itself rather than replacing itself with `sleep`, which would rename
/// the process. It traps `^C`: untrapped, bash takes a `sleep` that ended
/// normally as the `^C` came to have handled it and runs on.
pub fn dots_until_interrupted(agent: &Path) -> String {
    format!(
        "{} -c 'trap \"exit 130\" INT; while :; do printf . || exit 1; sleep 1; done'\r",
        agent.display()
    )
}

/// A script run as `sh FILE`: prints its size on each `SIGWINCH`, prints
/// `ready`, waits for `go`, prints 6 MB of `x` and `flooded`, then waits on.
pub fn repaints_on_resize_after(go: &Path) -> String {
    format!(
        "trap 'stty size' WINCH\n\
         printf 'ready\\n'\n\
         while [ ! -e {go} ]; do [ -t 0 ] || exit 1; sleep 0.05; done\n\
         head -c 6000000 /dev/zero | tr '\\0' x\n\
         printf '\\nflooded\\n'\n\
         while [ -t 0 ]; do sleep 0.05; done\n",
        go = go.display()
    )
}

/// A pane's command: notes its pid in `pid`, a line each start, then
/// [`exec_cat`].
pub fn notes_pid_then_cats(pid: &Path) -> String {
    sh_c(&format!("echo $$ >> {}; exec cat", pid.display()))
}

// Stand-ins a jar is started through, and their parts: not on a terminal,
// each gives up once its test's directory goes, or its test's process.

/// A `case` arm's wait for `go` to exist, given up once `go`'s directory
/// or the test process has gone: a step held until the test lets it go.
pub fn held_until(go: &Path) -> String {
    format!(
        "while [ -d {dir} ] && kill -0 {test} 2>/dev/null && [ ! -e {go} ]; do sleep 0.05; done",
        dir = go.parent().expect("a directory").display(),
        test = std::process::id(),
        go = go.display()
    )
}

/// A `spyc-jar` that touches `began` (when given) and runs `jar` once `go`
/// exists, giving up once `go`'s directory or the test process has gone.
pub fn gated_jar(began: Option<&Path>, go: &Path, jar: &Path) -> String {
    format!(
        "#!/bin/sh\n{began}while [ ! -e '{go}' ]; do [ -d '{dir}' ] && kill -0 {test} 2>/dev/null || exit 1; sleep 0.05; done\nexec '{jar}' \"$@\"\n",
        began = began.map_or_default(|b| format!(": > '{}'\n", b.display())),
        go = go.display(),
        dir = go.parent().expect("a directory").display(),
        test = std::process::id(),
        jar = jar.display(),
    )
}

/// A `spyc-jar` that runs `jar` for anything but a start (`--wire`); a
/// start notes its pid in `waiting` and waits for `go`, giving up once
/// `root` or the test process has gone.
pub fn jar_starting_on_go(waiting: &Path, go: &Path, root: &Path, jar: &Path) -> String {
    format!(
        "#!/bin/sh\ncase \"$1\" in --wire) ;; *) exec '{jar}' \"$@\";; esac\necho $$ > '{waiting}'\nwhile [ ! -e '{go}' ]; do [ -d '{root}' ] && kill -0 {test} 2>/dev/null || exit 1; sleep 0.05; done\nexec '{jar}' \"$@\"\n",
        jar = jar.display(),
        waiting = waiting.display(),
        go = go.display(),
        root = root.display(),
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
        "#!/bin/sh\ncase \"$1\" in --wire) ;; *) exec '{jar}' \"$@\";; esac\nif [ -e '{told}' ]; then\n rm -f '{told}'\n until grep -qsE '^  \"pid\": [0-9]' '{sessions}'/*.json || grep -qs 'autosave held' '{logs}'/spyc-debug-*.log; do\n  [ -d '{logs}' ] && kill -0 {test} 2>/dev/null || exit 1; sleep 0.1\n done\n echo $PPID > '{stopped}'; kill -STOP $PPID\nfi\nexec '{jar}' \"$@\"\n",
        jar = jar.display(),
        test = std::process::id(),
        told = told.display(),
        stopped = stopped.display(),
        sessions = sessions.display(),
        logs = logs.display(),
    )
}

/// A `spyc-jar` stand-in for an upgrade that refuses whatever it is asked,
/// touching `mark` first, so a test can tell its refusal from a system's.
pub fn refuses_every_start(mark: &Path) -> String {
    format!("#!/bin/sh\ntouch '{}'\nexit 1\n", mark.display())
}

/// A `spyc` stand-in for an upgrade: an argument but `-r` is refused,
/// `refused ARG` written to `said` and 2 its exit; else it writes
/// `ran PID told VALUE` there, `VALUE` its `SPYC_UPGRADED_IN_PLACE`.
pub fn spyc_refusing_all_but_restore(said: &Path) -> String {
    format!(
        "#!/bin/sh\n\
         for a in \"$@\"; do\n\
         case \"$a\" in -r) ;; *) echo \"refused $a\" > {said}; exit 2 ;; esac\n\
         done\n\
         echo \"ran $$ told ${{SPYC_UPGRADED_IN_PLACE-}}\" > {said}\n",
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

/// Every program and stand-in here, by name, its paths under `dir` (`go`
/// and `stop` never made), its script as `sh -c` runs it: a pane's command
/// is a command line, `sh -c` and all, which `sh -c` runs too.
pub fn catalog(dir: &Path) -> Vec<Program> {
    let mut all = programs(dir);
    all.extend(the_rest(dir));
    all
}

/// One entry of the [`catalog`].
fn p(name: &'static str, script: String, ends: Ends) -> Program {
    Program { name, script, ends }
}

/// The [`catalog`]'s programs before [`floods_until`].
fn programs(dir: &Path) -> Vec<Program> {
    use Ends::WithItsTerminal as Term;
    let file = dir.join("file");
    vec![
        p("cat", cat(), Term),
        p("exec_cat", exec_cat(), Term),
        p("sleeps", sleeps(), Term),
        p("exec_sleeps", exec_sleeps(), Term),
        p("exits", exits(3), Term),
        p("says", says("bye"), Term),
        p("says_then_exits", says_then_exits("bye", 7), Term),
        p("sleeps_then_exits", sleeps_then_exits(3, "bye", 7), Term),
        p("says_then_sleeps", says_then_sleeps("x"), Term),
        p("says_then_waits", says_then_waits("x"), Term),
        p("says_then_idles", says_then_idles("x"), Term),
        p("kills_itself", kills_itself(), Term),
        p("prints", prints(1_000_000, 'b'), Term),
        p(
            "prints_then_sleeps",
            prints_then_sleeps(1_000_000, 'b', 5),
            Term,
        ),
        p("on_go_prints", on_go_prints(2_000_000, 'a'), Term),
        p("on_go_prints_lines", on_go_prints_lines(3_000_000), Term),
        p(
            "prints_a_run_then_cats",
            prints_a_run_then_cats(2_000_000),
            Term,
        ),
        p("prints_then_cats", prints_then_cats(2_000_000), Term),
        p(
            "prints_lines_then_echoes",
            prints_lines_then_echoes(1_000_000),
            Term,
        ),
        p("echoes_lines", echoes_lines(), Term),
        p("echoes_lines_quietly", echoes_lines_quietly(), Term),
        p(
            "echoes_lines_flooding_on_request",
            echoes_lines_flooding_on_request(),
            Term,
        ),
        p("numbered_lines", numbered_lines(20_000), Term),
        p("counts_to", counts_to(3000), Term),
        p("counts_flat_out", counts_flat_out(), Term),
        p("counts_and_echoes", counts_and_echoes(), Term),
        p("ticks_and_copies_to", ticks_and_copies_to(&file), Term),
        p(
            "says_lines_from_and_copies_to",
            says_lines_from_and_copies_to(&dir.join("said"), &file),
            Term,
        ),
        p(
            "names_the_terminals_it_inherited",
            names_the_terminals_it_inherited(),
            Term,
        ),
        p("says_which_it_holds", says_which_it_holds([3, 4]), Term),
    ]
}

/// The rest of the [`catalog`], from [`floods_until`] on: the programs that
/// ignore the hangup or outlive their terminal, then the stand-ins.
fn the_rest(dir: &Path) -> Vec<Program> {
    use Ends::{WithItsDirectory as Dir, WithItsTerminal as Term};
    let (go, stop, file) = (dir.join("go"), dir.join("stop"), dir.join("file"));
    let jar = Path::new("/bin/true");
    vec![
        p("floods_until", floods_until(&stop, &file), Term),
        p("ignores_hangup", ignores_hangup(), Term),
        p(
            "ignores_terminate_until",
            ignores_terminate_until(&go),
            Term,
        ),
        p("outlives_its_terminal", outlives_its_terminal(dir), Dir),
        p(
            "outlives_its_terminal_noting_pid",
            outlives_its_terminal_noting_pid(&file, dir),
            Dir,
        ),
        p(
            "leaves_a_job_on_its_terminal",
            leaves_a_job_on_its_terminal(),
            Term,
        ),
        p("on_go_says_its_size", on_go_says_its_size(), Term),
        p("names_its_jar_then_cats", names_its_jar_then_cats(), Term),
        p("raw_ready_then_sleeps", raw_ready_then_sleeps(), Term),
        p(
            "raw_ready_then_copies_to",
            raw_ready_then_copies_to(&file),
            Term,
        ),
        p("raw_cat", raw_cat(), Term),
        p("raw_queries_then_cats", raw_queries_then_cats(), Term),
        p("marks", marks(&file), Term),
        p("refuses_every_start", refuses_every_start(&file), Term),
        p("marks_then_cats", marks_then_cats(&file), Term),
        p("marks_says_then_cats", marks_says_then_cats(&file), Term),
        p("notes_where_then_cats", notes_where_then_cats(), Term),
        p("says_where_it_runs", says_where_it_runs(), Term),
        p("says_where_it_started", says_where_it_started(), Term),
        p("says_what_it_ignores", says_what_it_ignores(), Term),
        p("reads_a_line_then_waits", reads_a_line_then_waits(), Term),
        p(
            "pushes_kitty_flags_in_a_job",
            pushes_kitty_flags_in_a_job(),
            Term,
        ),
        p("marks_then_waits_for", marks_then_waits_for(&go), Term),
        p("ticks_until_told", ticks_until_told(), Term),
        // Typed into a shell, its line ends in the `\r` that enters it.
        p(
            "dots_until_interrupted",
            dots_until_interrupted(Path::new("sh"))
                .trim_end()
                .to_string(),
            Term,
        ),
        p(
            "repaints_on_resize_after",
            repaints_on_resize_after(&go),
            Term,
        ),
        p("notes_pid_then_cats", notes_pid_then_cats(&file), Term),
        p("held_until", held_until(&go), Dir),
        p("gated_jar", gated_jar(Some(&file), &go, jar), Dir),
        p(
            "jar_starting_on_go",
            jar_starting_on_go(&file, &go, dir, jar),
            Dir,
        ),
        p(
            "jar_stopping_its_spyc_once_saved",
            jar_stopping_its_spyc_once_saved(&file, dir, dir, &stop, jar),
            Dir,
        ),
        p(
            "spyc_refusing_all_but_restore",
            spyc_refusing_all_but_restore(&file),
            Term,
        ),
    ]
}
