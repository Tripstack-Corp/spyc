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
//! A pid is read by the far side alone, only to say that a jar has gone, and
//! is never signalled.
//!
//! Both run the far `spyc-jar` from inside its store entry, once it passes the
//! rules it was put there by (`bootstrap::in_its_entry`).

use super::bootstrap::{in_its_entry, word};
use super::ssh::Link;
use super::{Failure, Ready};

/// Where the far side keeps the starts sent to it, under spyc's state.
const STARTS: &str = "jar-starts";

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
    /// It never ran anything, and never will.
    Never,
    /// Nothing can be told yet: why.
    Unknown(String),
}

/// The script that starts the jar named `name`, its start on standard input.
fn start_script(at: &Ready, name: &str) -> Result<String, Failure> {
    let state = &at.state;
    word(state)?;
    word(name)?;
    let entry = in_its_entry(&at.jar, &at.jar_sha256)?;
    Ok(format!(
        "{entry} g=\"{state}/{STARTS}\"; n=\"$g/{name}\"; \
         (umask 077; mkdir -p \"$g\") && chmod go-w \"$g\" || {{ echo \"failed $g can not be written\"; exit 0; }}; \
         ck \"$g\"; {SWEEP}; \
         mkdir \"$n\" 2>/dev/null || {{ echo \"failed its host was told to run it no more\"; exit 0; }}; \
         r=$(\"./$j\" --wire 1 --detach --env); echo \"$r\" > \"$n/said\"; echo \"$r\""
    ))
}

/// Records whose jar has gone, or whose start never came, a day old or more. A
/// start cut before it wrote what its jar said is kept.
const SWEEP: &str = "for d in \"$g\"/*; do test -d \"$d\" && test -n \"$(find \"$d\" -prune -mtime +0)\" || continue; \
     if test -e \"$d/off\"; then rm -rf \"$d\"; continue; fi; \
     test -r \"$d/said\" && read -r w p i < \"$d/said\" || continue; \
     test \"$w\" = ready && kill -0 \"$p\" 2>/dev/null || rm -rf \"$d\"; done";

/// The script that asks what became of the start `name`, whose jar's socket
/// is `socket`.
fn ask_script(at: &Ready, name: &str, socket: &str) -> Result<String, Failure> {
    let state = &at.state;
    for path in [state.as_str(), name, socket] {
        word(path)?;
    }
    let entry = in_its_entry(&at.jar, &at.jar_sha256)?;
    Ok(format!(
        "{entry} g=\"{state}/{STARTS}\"; n=\"$g/{name}\"; w=; p=; i=; \
         l=$(\"./$j\" probe \"{socket}\"); \
         test -r \"$n/said\" && read -r w p i < \"$n/said\"; \
         test \"$w\" = ready || i=; \
         test \"$l\" = held && {{ echo \"runs $i\"; exit 0; }}; \
         (umask 077; mkdir -p \"$g\") || {{ echo \"failed $g can not be written\"; exit 0; }}; ck \"$g\"; \
         if mkdir \"$n\" 2>/dev/null; then true > \"$n/off\"; echo never; exit 0; fi; \
         test -e \"$n/off\" && {{ echo never; exit 0; }}; \
         test -d \"$n\" || {{ echo \"failed $n can not be made\"; exit 0; }}; \
         test \"$w\" = failed && {{ echo never; exit 0; }}; \
         test \"$l\" = free && {{ echo gone; exit 0; }}; \
         test \"$w\" = ready || {{ echo \"unknown its start has not said how it went\"; exit 0; }}; \
         if kill -0 \"$p\" 2>/dev/null; then a=$(ps -o args= -p \"$p\" 2>/dev/null); \
         case \"$a\" in *spyc-jar*|\"\") echo \"unknown its jar runs there, its files gone\"; exit 0;; esac; fi; \
         echo gone"
    ))
}

/// What a jar's detached start printed, or the script's own refusal.
fn read_start(out: &str) -> Began {
    let line = out.lines().next().unwrap_or_default().trim();
    if let Some(said) = line.strip_prefix("failed ") {
        return Began::Refused(said.to_string());
    }
    if line == "nohash" {
        return Began::Refused("it has no sha256sum, shasum or openssl now".into());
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
