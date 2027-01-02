//! A tab's jar on a remote host, asked of the host itself (#2182): the script
//! that starts it, and the one that asks what became of a start.
//!
//! A start is sent once, under a name spyc chose before it sent it, and its
//! answer can be lost with the link. So the far side keeps one record of each
//! start, a directory by that name in `<state>/jar-starts`, made by `mkdir`,
//! which only one of two can win:
//!
//! - The start makes it before it runs anything, then writes what the jar said
//!   there (`said`), whether or not anyone is left to hear it.
//! - A question about a start that never came makes it instead (`off`), so
//!   that start, should it still come, runs nothing.
//!
//! What the question finds is then a fact ([`Word`]): the jar's lock is held;
//! the start never came and never will; or the jar has gone, by its lock or by
//! its process there. Anything less is [`Word::Unknown`], and is asked again.
//! A pid is read by the far side alone, only to say what has gone, and is
//! never signalled.
//!
//! A jar can go and leave its program, one that takes no hangup, so gone means
//! both: the program notes its own pid and start time in the record before it
//! runs (`program`, [`noting_itself`]), and one still there is
//! [`Word::Left`]. The record also names the machine and its boot (`machine`,
//! `boot`): two machines behind one name may share a home, and neither can say
//! anything of the other's pids ([`Word::Elsewhere`]).
//!
//! Both run the far `spyc-jar` from inside its store entry, once it passes the
//! rules it was put there by (`bootstrap::in_its_entry`).

use super::bootstrap::{in_its_entry, word};
use super::ssh::Link;
use super::{Failure, Ready};

/// Where the far side keeps the starts sent to it, under spyc's state.
const STARTS: &str = "jar-starts";

/// How many bytes a far jar's log keeps: 2 MiB more than another's, as its
/// last snapshot may be that much older (`pane::jar::snapshots`, #2834).
pub const RING: u64 = 6 << 20;

/// How far a far jar sends ahead of its owner's answers. A key, or the echo
/// of a `^c`, waits behind all of it: 2 s at 1 Mbit/s. A tab prints no more
/// than this in a round trip, 2.6 MB/s at 100 ms.
pub const WINDOW: u64 = 256 << 10;

/// How a start came out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Began {
    /// The jar listens; its instance, as `describe` gives it.
    Ready(String),
    /// Nothing was started: why.
    Refused(String),
    /// No answer came: it may have started. Why.
    Unheard(String),
}

/// What the far side says of a start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Word {
    /// Its jar runs; its instance, once the start wrote it.
    Runs(Option<String>),
    /// Its jar has gone, its program with it.
    Gone,
    /// Its jar has gone, and its program, or something in its session, this
    /// pid, still runs there.
    Left(u32),
    /// Another machine ran it, or this one before it restarted into something
    /// that can't be told from another: nothing here says what became of it.
    Elsewhere,
    /// It never ran anything, and never will.
    Never,
    /// Nothing can be told yet: why.
    Unknown(String),
}

/// What the far side is, for its records: `bt` prints its boot, `-` for one
/// it can't name, and the pid namespace; `mc` its machine, nothing when it
/// can't say. A boot's identifier is its own on every machine, so another
/// means another machine or a restart, and the machine tells which.
pub(super) const WHERE: &str = "bt() { a=$(cat /proc/sys/kernel/random/boot_id 2>/dev/null || \
     sysctl -n kern.bootsessionuuid 2>/dev/null); echo \"${a:--} $(readlink /proc/self/ns/pid 2>/dev/null)\"; }; \
     mc() { a=$(cat /etc/machine-id 2>/dev/null); test -n \"$a\" && { echo \"$a $(uname -n)\"; return 0; }; \
     ioreg -rd1 -c IOPlatformExpertDevice 2>/dev/null | grep IOPlatformUUID; }; ";

/// `st PID` prints when that process started, as its system counts it,
/// `ended` for one that has and is yet to be reaped, and nothing when it can't
/// tell. `/proc` first, as busybox's `ps` takes no `-p`.
const STARTED: &str = "st() { if test -d /proc/self; then a=$(cat \"/proc/$1/stat\" 2>/dev/null) || return 0; \
     e=\") \"; set -- ${a##*\"$e\"}; test $# -gt 19 || return 0; \
     test \"$1\" = Z || test \"$1\" = X && { echo ended; return 0; }; shift 19; echo \"$1\"; \
     else set -- $(LC_ALL=C TZ=UTC0 ps -o state= -o lstart= -p \"$1\" 2>/dev/null); test $# -gt 1 || return 0; \
     test \"${1#Z}\" = \"$1\" || { echo ended; return 0; }; shift; echo \"$*\"; fi; }; ";

/// What became of the start whose record is a directory:
///
/// - `lv PID START`: `no` once that process has gone, `reused` when its pid is
///   another's since, else `yes`, one it can't tell from it included.
/// - `kin PID`: a process still in the session or group `PID` led.
/// - `fate RECORD LOCK`: `elsewhere`, `cut` (the start never said how it
///   went), `jar` (its jar runs), `left PID` or `gone`. `LOCK` is what
///   `spyc-jar probe` said: a `free` one is a jar that ended without tidying
///   up, killed say, whose program's children count too.
const FATE: &str = "lv() { if test -d /proc/self; then test -d \"/proc/$1\" || { echo no; return 0; }; \
     else q=$(LC_ALL=C kill -0 \"$1\" 2>&1) || test \"${q%o such process*}\" = \"$q\" || { echo no; return 0; }; fi; \
     a=$(st \"$1\"); if test \"$a\" = ended; then echo no; \
     elif test -z \"$a\" || test -z \"$2\" || test \"$a\" = \"$2\"; then echo yes; else echo reused; fi; }; \
     kin() { if test -d /proc/self; then for d in /proc/[0-9]*; do \
     { read -r a < \"$d/stat\"; } 2>/dev/null || continue; e=\") \"; set -- \"$1\" ${a##*\"$e\"}; \
     test \"$4\" = \"$1\" || test \"$5\" = \"$1\" || continue; \
     test \"$2\" = Z || test \"$2\" = X && continue; echo \"${d##*/}\"; return 0; done; \
     else q=$(LC_ALL=C kill -0 -- \"-$1\" 2>&1) && { echo \"$1\"; return 0; }; \
     test \"${q%o such process*}\" = \"$q\" && echo \"$1\"; fi; }; \
     fate() { b=$(cat \"$1/boot\" 2>/dev/null); c=$(bt); \
     if test -n \"$b\"; then test \"$b\" = \"$c\" || { m=$(cat \"$1/machine\" 2>/dev/null); \
     if test \"${b%% *}\" = \"${c%% *}\" || test \"${b%% *}\" = - || test \"${c%% *}\" = - || test -z \"$m\"; then echo elsewhere; \
     elif test \"$m\" = \"$(mc)\"; then echo gone; else echo elsewhere; fi; return 0; }; fi; \
     w=; p=; i=; s=; test -r \"$1/said\" && read -r w p i < \"$1/said\"; test -r \"$1/jar\" && read -r s < \"$1/jar\"; \
     test \"$w\" = failed && { echo gone; return 0; }; \
     test \"$2\" = free || { test \"$w\" = ready || { echo cut; return 0; }; \
     test \"$(lv \"$p\" \"$s\")\" = yes && { echo jar; return 0; }; }; \
     q=; t=; test -r \"$1/program\" && read -r q t < \"$1/program\"; test -n \"$q\" || { echo gone; return 0; }; \
     x=$(lv \"$q\" \"$t\"); test \"$x\" = yes && { echo \"left $q\"; return 0; }; \
     test \"$x\" = no && test \"$2\" = free && x=$(kin \"$q\") && test -n \"$x\" && { echo \"left $x\"; return 0; }; \
     echo gone; }; ";

/// Before a line of several commands. The `SIGTERM` that asks a tab to end reaches
/// what the line runs too, as this shell has no job control. The shell would be gone
/// at once and its jar with it, whose hangup cuts a server's clean-up short and whose
/// kill never comes for what ignores both. So it waits: a trap runs once the command
/// in front has ended, and the sleep is longer than any grace spyc gives (2 s). Only a
/// `SIGTERM` from elsewhere is left to end it. `exec` and every program get the
/// signal's own way back.
const WAITS_FOR_THE_KILL: &str = "trap \"sleep 3; trap - TERM; kill $$\" TERM; ";

/// The arguments of a program that notes itself, then runs `command`, having
/// printed the line `said` first when there is one.
///
/// It writes its own pid and when it started in the record of the start
/// `name`, and `exec` keeps both. One that can't be noted isn't run, as
/// nothing could tell afterwards whether it still does. A line of one program
/// is given an `exec` as here ([`crate::shell::exec_command`]): some shells,
/// dash for one, stay as the parent of what they run last, and it is that
/// shell that a signal would end. Any other line keeps its shell, which
/// [waits for the kill](WAITS_FOR_THE_KILL).
pub fn noting_itself(at: &Ready, name: &str, command: &str, said: Option<&str>) -> Vec<String> {
    let says = said.map_or_else(String::new, |line| {
        format!("printf '%s\\n' {}; ", crate::shell::shell_quote(line))
    });
    let note = format!(
        "{STARTED}echo \"$$ $(st $$)\" > \"$1\" || {{ echo \"spyc: nothing was started, as $1 can't be written\"; \
         exit 126; }}; {says}exec /bin/sh -c \"$2\""
    );
    let record = format!("{}/{STARTS}/{name}/program", at.state);
    let mut line = crate::shell::exec_command(command);
    if line == command {
        line.insert_str(0, WAITS_FOR_THE_KILL);
    }
    ["/bin/sh", "-c", &note, "spyc", &record, &line]
        .map(str::to_string)
        .to_vec()
}

/// The script that starts the jar named `name`, its start on standard input.
fn start_script(at: &Ready, name: &str) -> Result<String, Failure> {
    let state = &at.state;
    word(state)?;
    word(name)?;
    let entry = in_its_entry(&at.jar, &at.jar_sha256)?;
    Ok(format!(
        "{entry} {WHERE}{STARTED}{FATE}g=\"{state}/{STARTS}\"; n=\"$g/{name}\"; \
         (umask 077; mkdir -p \"$g\") && chmod go-w \"$g\" || {{ echo \"failed $g can not be written\"; exit 0; }}; \
         ck \"$g\"; \
         mkdir \"$n\" 2>/dev/null || {{ echo \"failed its host was told to run it no more\"; exit 0; }}; \
         mc > \"$n/machine\"; bt > \"$n/boot\" && test -s \"$n/boot\" || \
         {{ true > \"$n/off\"; echo \"failed $n can not be written\"; exit 0; }}; \
         r=$(\"./$j\" --wire 1 --detach --env --ring {RING} --window {WINDOW}); set -- $r; test \"$1\" = ready && st \"$2\" > \"$n/jar\"; \
         echo \"$r\" > \"$n/said\"; echo \"$r\"; {SWEEP}"
    ))
}

/// Removes the records a month old or more of a start that never came, or whose
/// jar and program have gone. A start cut before it wrote what its jar said is
/// kept, and another machine's. The start has been answered by then, and its
/// `ssh` waits for nothing that holds none of its output.
const SWEEP: &str = "(cd \"$g\" && for d in $(find . -name . -o -type d -prune -mtime +30 -print); do d=\"$g/${d#./}\"; \
     if test -e \"$d/off\"; then rm -rf \"$d\"; continue; fi; \
     test \"$(fate \"$d\")\" = gone && rm -rf \"$d\"; done) < /dev/null > /dev/null 2>&1 &";

/// The script that asks what became of the start `name`, whose jar's socket
/// is `socket`. A program found left is looked for once more, a second later:
/// one its jar's end hangs up may not have ended yet.
fn ask_script(at: &Ready, name: &str, socket: &str) -> Result<String, Failure> {
    let state = &at.state;
    for path in [state.as_str(), name, socket] {
        word(path)?;
    }
    let entry = in_its_entry(&at.jar, &at.jar_sha256)?;
    Ok(format!(
        "{entry} {WHERE}{STARTED}{FATE}g=\"{state}/{STARTS}\"; n=\"$g/{name}\"; w=; p=; i=; \
         l=$(\"./$j\" probe \"{socket}\"); \
         test -r \"$n/said\" && read -r w p i < \"$n/said\"; \
         test \"$w\" = ready || i=; \
         test \"$l\" = held && {{ echo \"runs $i\"; exit 0; }}; \
         (umask 077; mkdir -p \"$g\") || {{ echo \"failed $g can not be written\"; exit 0; }}; ck \"$g\"; \
         if mkdir \"$n\" 2>/dev/null; then true > \"$n/off\"; echo never; exit 0; fi; \
         test -e \"$n/off\" && {{ echo never; exit 0; }}; \
         test -d \"$n\" || {{ echo \"failed $n can not be made\"; exit 0; }}; \
         test \"$w\" = failed && {{ echo never; exit 0; }}; \
         f=$(fate \"$n\" \"$l\"); test \"${{f#left}}\" = \"$f\" || {{ sleep 1; f=$(fate \"$n\" \"$l\"); }}; \
         if test \"$f\" = cut; then echo \"unknown its start has not said how it went\"; \
         elif test \"$f\" = jar; then echo \"unknown its jar runs there, its files gone\"; else echo \"$f\"; fi"
    ))
}

/// What a jar's detached start printed, or the script's own refusal.
fn read_start(out: &str) -> Began {
    let line = out.lines().next().unwrap_or_default().trim();
    if let Some(said) = line.strip_prefix("failed ") {
        return Began::Refused(said.to_string());
    }
    if line == "nohash" {
        return Began::Refused("it has no sha256sum, shasum or openssl that works now".into());
    }
    let mut words = line.split_whitespace();
    match (words.next(), words.next(), words.next(), words.next()) {
        (Some("ready"), Some(pid), Some(instance), None) if pid.parse::<u32>().is_ok() => {
            Began::Ready(instance.to_string())
        }
        _ => Began::Unheard(format!("its start said {line:?}")),
    }
}

/// [`ask_script`]'s answer.
fn read_ask(out: &str) -> Word {
    let line = out.lines().next().unwrap_or_default().trim();
    let (what, rest) = line.split_once(' ').unwrap_or((line, ""));
    match what {
        "runs" => Word::Runs((!rest.is_empty()).then(|| rest.to_string())),
        "gone" => Word::Gone,
        "never" => Word::Never,
        "elsewhere" => Word::Elsewhere,
        "left" => rest
            .trim()
            .parse()
            .map_or_else(|_| Word::Unknown(format!("it said {line:?}")), Word::Left),
        "unknown" | "failed" => Word::Unknown(rest.to_string()),
        _ => Word::Unknown(format!("it said {line:?}")),
    }
}

/// Start the jar named `name` on the host `at`, `start` its start as
/// `spyc-jar` reads it.
// SPYC-TRAP(remote-start-once): a start that may have been sent is never
// read as not started; only its host says that, asked by its name.
pub fn start(link: &Link, at: &Ready, name: &str, start: &[u8]) -> Began {
    let script = match start_script(at, name) {
        Ok(script) => script,
        Err(e) => return Began::Refused(e.to_string()),
    };
    match link.run_script(&script, start, "starting the tab") {
        Ok(ran) if ran.code == Some(0) => read_start(&ran.out),
        // The script's own ends, before anything ran: a directory there that
        // spyc won't use says why on its last line.
        Ok(ran) if ran.code == Some(7) => {
            Began::Refused(Failure::Untrusted(super::ssh::last_line(&ran.out)).to_string())
        }
        Ok(ran) => Began::Unheard(format!(
            "its start ended with {:?}: {}",
            ran.code,
            super::ssh::last_line(&ran.err)
        )),
        Err(super::ssh::Unrun::NotSent(why)) => Began::Refused(why),
        Err(super::ssh::Unrun::Cut(failure)) => Began::Unheard(failure.to_string()),
    }
}

/// Ask the host `at` what became of the start `name`, whose jar's socket is
/// `socket`. `Err` when the host can't be asked.
pub fn ask(link: &Link, at: &Ready, name: &str, socket: &str) -> Result<Word, Failure> {
    let ran = link
        .run_script(&ask_script(at, name, socket)?, b"", "asking for the tab")
        .map_err(super::ssh::Unrun::into_failure)?;
    match ran.code {
        Some(0) => Ok(read_ask(&ran.out)),
        Some(7) => Err(Failure::Untrusted(super::ssh::last_line(&ran.out))),
        _ => Err(Failure::Other(format!(
            "the far side didn't answer ({})",
            super::ssh::last_line(&ran.err)
        ))),
    }
}

#[cfg(test)]
#[path = "far_jar_tests.rs"]
mod tests;
