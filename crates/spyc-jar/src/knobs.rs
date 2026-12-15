//! A debug build's knobs: the variables a test sets to reach a pause point,
//! a fault point or a shortened wait, in spyc or in its jar (#1793).
//!
//! A spyc passes no knob on to anything it starts, including what starts
//! from its own environment without it (Lua's `os.execute`, a crate's
//! launcher). So a debug spyc started with a knob in its environment
//! `exec`s itself at once with every knob taken out of the environment and
//! handed over as hidden arguments ([`take`]), which the new image reads
//! into this process's snapshot. Every knob is read here ([`var`],
//! [`var_os`]): from the snapshot in a spyc, from the environment in a
//! process that took none (a jar, a test binary). A spyc hands a jar the
//! jar's own knobs on its start ([`for_jar`]) and a spyc it runs in a jar
//! its knobs as arguments ([`spyc_args`]); the jar passes none on to its
//! program ([`passed_on`], [`scrub`]). An `:upgrade` in place hands its new
//! image the knobs in its environment and none of the hidden arguments
//! ([`all`], [`args_os`]), as the image may be a build that knows none of
//! them. A release build holds no knob's name and no hidden argument.

#[cfg(debug_assertions)]
use std::ffi::{OsStr, OsString};
#[cfg(debug_assertions)]
use std::sync::OnceLock;

/// Every knob spyc or its jar reads.
#[cfg(debug_assertions)]
pub const NAMES: [&str; 25] = [
    "SPYC_JAR_TEST_LIFELINE",
    "SPYC_PAUSE",
    "SPYC_PAUSE_DIR",
    "SPYC_PAUSE_AT",
    "SPYC_PANIC_AT",
    "SPYC_HANDOVER_FAULT",
    "SPYC_JAR_PAUSE",
    "SPYC_JAR_PAUSE_DIR",
    "SPYC_JAR_PANIC_AT",
    "SPYC_JAR_PANIC",
    "SPYC_JAR_TIMEOUT_FAULT",
    "SPYC_JAR_RESUME_FAULT",
    "SPYC_JAR_THREAD_FAULT",
    "SPYC_JAR_HOLDER_FAULT",
    "SPYC_JAR_STRETCH",
    "SPYC_JAR_END_GAP",
    "SPYC_JAR_HOLD_WRITERS",
    "SPYC_JAR_SOCKET_CHECK_MS",
    "SPYC_JAR_SOCKET_FIRST_CHECK_MS",
    "SPYC_JAR_START_NOTICE_MS",
    "SPYC_ATTACH_HOLD_INPUT",
    "SPYC_JAR_REAP_FAULT",
    "SPYC_JAR_LOCK_FAULT",
    "SPYC_RELEASE_ANSWER_WAIT_MS",
    "SPYC_RELEASE_LOOP_WAIT_MS",
];

/// The hidden argument that hands a spyc one knob, `NAME=VALUE`; only
/// leading ones count.
#[cfg(debug_assertions)]
const ARG: &str = "--spyc-debug-knob=";

/// The knobs this spyc took at its start ([`take`]).
#[cfg(debug_assertions)]
static TAKEN: OnceLock<Vec<(String, OsString)>> = OnceLock::new();

/// The value of the knob `name`, as `std::env::var_os` gives one.
#[cfg(debug_assertions)]
pub fn var_os(name: &str) -> Option<OsString> {
    TAKEN.get().map_or_else(
        || std::env::var_os(name),
        |taken| {
            taken
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.clone())
        },
    )
}

/// The value of the knob `name`, as `std::env::var` gives one.
#[cfg(debug_assertions)]
pub fn var(name: &str) -> Result<String, std::env::VarError> {
    var_os(name)
        .ok_or(std::env::VarError::NotPresent)?
        .into_string()
        .map_err(std::env::VarError::NotUnicode)
}

/// Whether `key` names a knob: never one this process passes on.
#[cfg(debug_assertions)]
pub fn is_knob(key: &OsStr) -> bool {
    NAMES.iter().any(|k| key == *k)
}

/// Whether a process passes the variable `key` on to one it starts: never
/// a knob. A release build holds no knob's name.
#[cfg(debug_assertions)]
pub fn passed_on(key: &OsStr) -> bool {
    !is_knob(key)
}

#[cfg(not(debug_assertions))]
pub const fn passed_on(_: &std::ffi::OsStr) -> bool {
    true
}

/// Take every knob out of `cmd`'s environment.
#[cfg(debug_assertions)]
pub fn scrub(cmd: &mut std::process::Command) {
    for k in NAMES {
        cmd.env_remove(k);
    }
}

#[cfg(not(debug_assertions))]
pub const fn scrub(_: &mut std::process::Command) {}

/// The jar's own knobs (each `SPYC_JAR_…`), of those this process has: what
/// a spyc hands each jar it starts.
#[cfg(debug_assertions)]
pub fn for_jar() -> Vec<(String, OsString)> {
    NAMES
        .iter()
        .filter(|k| k.split('_').nth(1) == Some("JAR"))
        .filter_map(|k| var_os(k).map(|v| ((*k).to_string(), v)))
        .collect()
}

#[cfg(not(debug_assertions))]
pub const fn for_jar() -> Vec<(String, std::ffi::OsString)> {
    Vec::new()
}

/// The hidden arguments that hand a spyc this one's knobs, but for its
/// pause points' (`SPYC_PAUSE`, `SPYC_PAUSE_DIR`), which are this spyc's
/// alone: for the spyc it runs in a jar, after `argv[0]`.
#[cfg(debug_assertions)]
pub fn spyc_args() -> Vec<String> {
    let mine = [crate::pause::SPYC.points, crate::pause::SPYC.dir];
    NAMES
        .iter()
        .filter(|k| !mine.contains(k))
        .filter_map(|k| var_os(k).map(|v| format!("{ARG}{k}={}", v.to_string_lossy())))
        .collect()
}

#[cfg(not(debug_assertions))]
pub const fn spyc_args() -> Vec<String> {
    Vec::new()
}

/// Every knob this process has: for the new image an `:upgrade` in place
/// `exec`s, in its environment, as a spyc started anew is handed them.
#[cfg(debug_assertions)]
pub fn all() -> Vec<(String, OsString)> {
    NAMES
        .iter()
        .filter_map(|k| var_os(k).map(|v| ((*k).to_string(), v)))
        .collect()
}

#[cfg(not(debug_assertions))]
pub const fn all() -> Vec<(String, std::ffi::OsString)> {
    Vec::new()
}

/// This process's arguments, `argv[0]` first, without the hidden ones
/// that handed it its knobs: for an `:upgrade` in place, whose new image
/// may be a build that knows none of them.
#[cfg(debug_assertions)]
pub fn args_os() -> Vec<OsString> {
    use std::os::unix::ffi::OsStrExt;
    let mut words = std::env::args_os();
    let mut out: Vec<OsString> = words.next().into_iter().collect();
    out.extend(words.skip_while(|w| w.as_bytes().starts_with(ARG.as_bytes())));
    out
}

#[cfg(not(debug_assertions))]
pub fn args_os() -> Vec<std::ffi::OsString> {
    std::env::args_os().collect()
}

/// A spyc's first step: the arguments it parses, given its own, `argv[0]`
/// first.
///
/// In a debug build, the knobs its leading hidden arguments hand it become
/// its snapshot. If any knob is in its environment, it `exec`s itself
/// instead, every knob taken out of the environment and handed over as a
/// hidden argument, and returns only the `exec`'s error. A release build
/// takes none and returns the arguments as they are.
#[cfg(debug_assertions)]
pub fn take(argv: Vec<OsString>) -> std::io::Result<Vec<OsString>> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::process::CommandExt;
    let mut words = argv.into_iter();
    let program = words.next().unwrap_or_default();
    let mut taken: Vec<(String, OsString)> = Vec::new();
    let mut rest: Vec<OsString> = Vec::new();
    for word in words.by_ref() {
        let handed = word.as_bytes().strip_prefix(ARG.as_bytes()).and_then(|kv| {
            let eq = kv.iter().position(|b| *b == b'=')?;
            let name = std::str::from_utf8(&kv[..eq]).ok()?;
            let name = NAMES.iter().find(|k| **k == name)?;
            Some((
                (*name).to_string(),
                OsStr::from_bytes(&kv[eq + 1..]).to_os_string(),
            ))
        });
        if let Some(knob) = handed {
            taken.push(knob);
        } else {
            rest.push(word);
            break;
        }
    }
    rest.extend(words);
    let in_env: Vec<(String, OsString)> = NAMES
        .iter()
        .filter_map(|k| std::env::var_os(k).map(|v| ((*k).to_string(), v)))
        .collect();
    if in_env.is_empty() {
        let _ = TAKEN.set(taken);
        let mut parsed = vec![program];
        parsed.extend(rest);
        return Ok(parsed);
    }
    taken.retain(|(k, _)| !in_env.iter().any(|(e, _)| e == k));
    taken.extend(in_env);
    let mut cmd = std::process::Command::new(std::env::current_exe()?);
    cmd.arg0(&program);
    for (k, v) in &taken {
        let mut handed = OsString::from(format!("{ARG}{k}="));
        handed.push(v);
        cmd.arg(handed);
    }
    cmd.args(&rest);
    scrub(&mut cmd);
    Err(cmd.exec())
}

#[cfg(not(debug_assertions))]
pub const fn take(args: Vec<std::ffi::OsString>) -> std::io::Result<Vec<std::ffi::OsString>> {
    Ok(args)
}
