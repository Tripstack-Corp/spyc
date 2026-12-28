//! No test starts a real agent: `claude`, `codex`, `agy` and `zot`, wherever a
//! test's programs look for them, are `tests/no-agents/bin`'s, which start
//! nothing. A test that wants an agent makes a stand-in of its own.
//!
//! Before any test of a process runs, [`before_any_test`] puts that folder on
//! the process's `PATH`, which all it starts inherits, and gives zsh start-up
//! files that leave `PATH` so. A test that gives a program a `PATH` of its own
//! starts it through `fork_lock` ([`told`]) or in a tab ([`tell`]), and the
//! folder goes into that one too. It goes behind the folders a test made
//! ([`a_tests_own`]) and before any other, so a test's own stand-in is found
//! first and the user's agent never is.
//!
//! One that is started all the same writes the test's name ([`name`]) and its
//! own command line to the process's record. The test's next look, in whatever
//! wait it is in (`patience`), fails it with that line. A test with no wait
//! left can end first: what the record then holds fails the run as the process
//! ends ([`at_the_end`]).
//!
//! Out of reach: an agent named by its full path, and one started with neither
//! this `PATH` nor a tab's, as by a shell whose start-up files set another.
//! bash has no variable for where its files are but `HOME`.
//!
//! Part of `fork_lock`, which every test crate that starts a process includes.
#![allow(
    dead_code,
    reason = "each test crate that includes this file uses only part of it"
)]

use std::cell::RefCell;
use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

/// The variable that names the record: the outermost test process's, which the
/// test binaries it runs as helpers write to as well.
const RECORD: &str = "SPYC_TEST_AGENT_RECORD";

/// The variable that tells a program which test started it.
const NAME: &str = "SPYC_TEST_NAME";

/// Where the refusing agents and zsh's start-up files are.
fn ours() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/no-agents")
}

/// The folder of refusing agents.
pub fn folder() -> PathBuf {
    ours().join("bin")
}

/// The folder of zsh's start-up files, a test process's `ZDOTDIR`.
pub fn zsh_files() -> PathBuf {
    ours().join("zsh")
}

// Run by the loader before `main`, so before the test harness starts a thread:
// `std` has no such hook, and `set_var` is sound only then.
#[used]
#[cfg_attr(target_os = "macos", unsafe(link_section = "__DATA,__mod_init_func"))]
#[cfg_attr(not(target_os = "macos"), unsafe(link_section = ".init_array"))]
static FIRST: extern "C" fn() = before_any_test;

extern "C" fn before_any_test() {
    if !folder().join("claude").is_file() {
        eprintln!(
            "{} isn't there, so a test could start a real agent: run the tests where they were built",
            folder().display()
        );
        std::process::abort();
    }
    let path = std::env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into());
    let of_a_test = std::env::var_os(RECORD).is_some();
    // SAFETY: the loader runs this before `main`, on the process's only
    // thread, so nothing reads the environment meanwhile.
    unsafe {
        std::env::set_var("PATH", guarded(&path));
        if !of_a_test {
            std::env::set_var("ZDOTDIR", zsh_files());
            std::env::set_var(RECORD, new_record());
        }
    }
    if !of_a_test {
        // SAFETY: `at_the_end` is there as long as the process is, and takes
        // and returns nothing, as `atexit` asks.
        unsafe { libc::atexit(at_the_end) };
    }
    spyc_jar::patience::on_each_tick(fail_if_this_test_started_one);
}

/// This process's record, not there until an agent is started.
fn new_record() -> PathBuf {
    let record = std::env::temp_dir().join(format!("spyc-test-agents-{}", std::process::id()));
    // One a process that had this pid left.
    let _ = std::fs::remove_file(&record);
    record
}

/// `path` with the refusing agents behind the folders a test made and before
/// every other. A `PATH` of a test's folders alone finds no real agent, and is
/// left as it is.
pub fn guarded(path: &OsStr) -> OsString {
    let folder = folder();
    let mut dirs: Vec<PathBuf> = std::env::split_paths(path)
        .filter(|d| *d != folder)
        .collect();
    let Some(at) = dirs.iter().position(|dir| !a_tests_own(dir)) else {
        return path.to_owned();
    };
    dirs.insert(at, folder);
    // A folder with a `:` in its name can't be on a PATH.
    std::env::join_paths(dirs).unwrap_or_else(|_| path.to_owned())
}

/// Whether `dir`, on a `PATH`, is one a test made: under a temporary
/// directory, or relative to the one the program starts in.
fn a_tests_own(dir: &Path) -> bool {
    let temp = std::env::temp_dir();
    dir.is_relative()
        || dir.starts_with(&temp)
        || std::fs::canonicalize(&temp).is_ok_and(|temp| dir.starts_with(temp))
        || ["/tmp", "/private/tmp"]
            .iter()
            .any(|tmp| dir.starts_with(tmp))
}

thread_local! {
    /// The test this thread works for, on a thread it isn't named for.
    static WORKS_FOR: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// The test this thread is one of, by the thread's name, which libtest gives
/// it: `None` on a thread that names none. In a test binary run as a helper it
/// is the test that ran it.
fn name() -> Option<String> {
    std::env::var(NAME)
        .ok()
        .or_else(|| WORKS_FOR.with_borrow(Clone::clone))
        .or_else(|| std::thread::current().name().map(str::to_owned))
}

/// `work` for another thread, which works for this one's test.
pub fn for_this_test<T>(work: impl FnOnce() -> T) -> impl FnOnce() -> T {
    let name = name();
    move || {
        WORKS_FOR.set(name);
        work()
    }
}

/// `env`, a tab's or a capture's: its `PATH`s [`guarded`], and the test named.
pub fn tell(env: &mut Vec<(String, String)>) {
    for (_, path) in env.iter_mut().filter(|(key, _)| key == "PATH") {
        if let Ok(with) = guarded(OsStr::new(path)).into_string() {
            *path = with;
        }
    }
    env.extend(name().map(|name| (NAME.to_owned(), name)));
}

/// `command`, about to be started: a `PATH` it is given [`guarded`], the test
/// and its record named, whatever became of this process's environment.
pub fn told(command: &mut Command) {
    let path = command
        .get_envs()
        .find(|(key, _)| *key == "PATH")
        .and_then(|(_, path)| path.map(guarded));
    command.envs(path.map(|path| ("PATH", path)));
    command.envs(names());
}

/// [`told`], for a program on a terminal portable-pty starts.
pub fn told_on_a_terminal(command: &mut portable_pty::CommandBuilder) {
    if let Some(path) = command.get_env("PATH").map(guarded) {
        command.env("PATH", path);
    }
    for (key, value) in names() {
        command.env(key, value);
    }
}

/// The variables a refusing agent writes its line by.
fn names() -> impl Iterator<Item = (&'static str, OsString)> {
    let record = std::env::var_os(RECORD).map(|record| (RECORD, record));
    record
        .into_iter()
        .chain(name().map(|name| (NAME, name.into())))
}

/// How many of the record's lines have failed a test.
static SAID: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// The record's lines that have failed no test: each its place, the test that
/// started the agent, and what was started.
fn unsaid(said: &[usize]) -> Vec<(usize, String, String)> {
    let Some(text) = std::env::var_os(RECORD).and_then(|at| std::fs::read(at).ok()) else {
        return Vec::new();
    };
    String::from_utf8_lossy(&text)
        .lines()
        .enumerate()
        .filter(|(at, _)| !said.contains(at))
        .filter_map(|(at, line)| {
            let (test, agent) = line.split_once('\t')?;
            Some((at, test.to_owned(), agent.to_owned()))
        })
        .collect()
}

/// Fail this thread's test if an agent was started by it.
fn fail_if_this_test_started_one() {
    let Some(name) = name() else { return };
    let mut said = SAID
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some((at, test, agent)) = unsaid(&said).into_iter().find(|(_, test, _)| *test == name)
    else {
        return;
    };
    said.push(at);
    drop(said);
    panic!("{}", started(&test, &agent));
}

fn started(test: &str, agent: &str) -> String {
    let test = if test.is_empty() {
        "a thread that names no test"
    } else {
        test
    };
    format!(
        "{test} started {agent}: a test starts no agent but a stand-in of its own, in a folder \
         it made (src/no_agents.rs)"
    )
}

/// The process ends: fail it if an agent was started and failed no test.
extern "C" fn at_the_end() {
    let left = unsaid(
        &SAID
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    );
    if let Some(record) = std::env::var_os(RECORD) {
        let _ = std::fs::remove_file(record);
    }
    if left.is_empty() {
        return;
    }
    let mut err = std::io::stderr();
    for (_, test, agent) in left {
        // Not `eprintln`, which panics where standard error is closed.
        let _ = writeln!(err, "FAILED after its test: {}", started(&test, &agent));
    }
    // SAFETY: it ends the process at once, whatever other threads do.
    unsafe { libc::_exit(101) };
}
