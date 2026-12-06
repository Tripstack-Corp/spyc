//! Every program `test_programs` names ends once its terminal does, as a
//! killed jar leaves it: each runs in a jar, in a directory of its own,
//! every jar is killed, which closes its terminal's other end, and the test
//! waits, through [`Patience`], until nothing the programs started is left.
//! A stand-in, or a program meant to outlive its terminal, ends once its
//! directory goes, which the test then removes. And each ends on its own
//! within its cap, its terminal alive. What is left at the hang guard is
//! named in its message and killed.

use std::path::Path;

use super::test_programs::{Ends, Program, catalog};
use super::*;
use crate::programs::Fork;

/// How long the test sleeps between looks for what the programs left.
const LOOK_EVERY: Duration = Duration::from_millis(100);

/// One program started for the test, in its jar.
struct Started {
    program: Program,
    dir: PathBuf,
    jar: Jar,
    /// The program's pid, which leads its session and its process group.
    leader: u32,
    /// The jar's owner, which keeps its terminal read.
    _owner: Client,
}

/// The live processes (not zombies) the program led by `leader` left: its
/// process group's, and on Linux its session's, which holds a job it moved
/// to a group of its own.
fn left_by(leader: u32) -> Vec<u32> {
    let out = Command::new("ps")
        .args(["-A", "-o", "pid=,pgid=,stat="])
        .fork_output()
        .expect("ps");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let mut words = l.split_whitespace();
            let pid: u32 = words.next()?.parse().ok()?;
            let group: u32 = words.next()?.parse().ok()?;
            let live = !words.next()?.starts_with('Z');
            (live && (group == leader || in_session(pid, leader))).then_some(pid)
        })
        .collect()
}

#[cfg(target_os = "linux")]
fn in_session(pid: u32, session: u32) -> bool {
    i32::try_from(pid)
        .ok()
        .and_then(|p| nix::unistd::getsid(Some(nix::unistd::Pid::from_raw(p))).ok())
        .is_some_and(|sid| u32::try_from(sid.as_raw()).ok() == Some(session))
}

/// macOS revokes a terminal whose session leader has gone, so a job left
/// on it ends with it; its group is what's looked at.
#[cfg(not(target_os = "linux"))]
const fn in_session(_: u32, _: u32) -> bool {
    false
}

/// Each program that has left something live, with the pids.
fn outliving(started: &[Started]) -> Vec<(&'static str, Vec<u32>)> {
    started
        .iter()
        .map(|s| (s.program.name, left_by(s.leader)))
        .filter(|(_, pids)| !pids.is_empty())
        .collect()
}

/// What the programs left, killed however the test ends.
struct Leftovers<'a>(&'a [Started]);

impl Drop for Leftovers<'_> {
    fn drop(&mut self) {
        for pid in outliving(self.0).iter().flat_map(|(_, pids)| pids) {
            if let Some(pid) = i32::try_from(*pid)
                .ok()
                .and_then(rustix::process::Pid::from_raw)
            {
                let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
            }
        }
    }
}

/// Each program of the catalogue started in a jar of its own, in a
/// directory of its own under `root`, the jar given `env`, and owned.
fn start_each(root: &Path, env: &[(&str, &Path)]) -> Vec<Started> {
    let count = catalog(root).len();
    assert!(
        count > 20,
        "premise: the catalogue lists the programs ({count})"
    );
    let mut started = Vec::new();
    for i in 0..count {
        let dir = root.join(i.to_string());
        std::fs::create_dir(&dir).expect("the program's directory");
        let program = catalog(&dir).swap_remove(i);
        // In its own directory, where a program that writes beside it
        // (`../where`) writes into the test's.
        let script = format!("cd '{}' || exit 1; {}", dir.display(), program.script);
        let mut jar = Jar::start_env(env, &[], &["/bin/sh", "-c", &script, "sh", "--wire"]);
        let owner = jar.connect(Role::Owner);
        let leader = jar.program.expect("the program's pid");
        started.push(Started {
            program,
            dir,
            jar,
            leader,
            _owner: owner,
        });
    }
    started
}

/// Wait, through [`Patience`], until nothing the programs started is left.
fn until_none_left(started: &[Started], what: &str) {
    let mut patience = Patience::new(what);
    loop {
        let outlived = outliving(started);
        if outlived.is_empty() {
            break;
        }
        patience.tick(|| format!("these programs outlived it: {outlived:?}"));
        std::thread::sleep(LOOK_EVERY);
    }
}

#[test]
fn every_test_program_ends_once_its_terminal_has() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut started = start_each(root.path(), &[]);
    for s in &mut started {
        s.jar.process.kill().expect("kill the jar");
        s.jar.process.wait().expect("reap the jar");
        if s.program.ends == Ends::WithItsDirectory {
            std::fs::remove_dir_all(&s.dir).expect("remove the program's directory");
        }
    }
    let _leftovers = Leftovers(&started);
    until_none_left(
        &started,
        "every program's end, its terminal or directory gone",
    );
}

/// The variable that sets a program's cap, in seconds, which a test of the
/// cap shortens.
const CAP: &str = "SPYC_TEST_PROGRAM_CAP";

/// Every program ends on its own within its cap, its terminal alive and
/// owned and its directory there: a program that waits on a live terminal
/// for ever is ended by its cap, never by a look at its terminal. The cap
/// is two seconds here.
#[test]
fn every_test_program_ends_on_its_own_within_its_cap() {
    let root = tempfile::tempdir().expect("tempdir");
    let started = start_each(root.path(), &[(CAP, Path::new("2"))]);
    let _leftovers = Leftovers(&started);
    until_none_left(
        &started,
        "every program's end at its cap, its terminal alive",
    );
}

/// The catalogue names every program the module holds, so the test above
/// runs each.
#[test]
fn the_catalog_names_every_program() {
    let src = include_str!("../../src/test_programs.rs");
    let named: Vec<&str> = catalog(std::path::Path::new("/nowhere"))
        .iter()
        .map(|p| p.name)
        .collect();
    let defined: Vec<&str> = src
        .lines()
        .filter_map(|l| l.strip_prefix("pub fn "))
        .filter_map(|l| l.split('(').next())
        .filter(|name| !["sh_c", "catalog"].contains(name))
        .collect();
    assert!(
        defined.len() > 40,
        "premise: the module's programs were read ({})",
        defined.len()
    );
    let missing: Vec<&&str> = defined.iter().filter(|d| !named.contains(d)).collect();
    assert!(
        missing.is_empty(),
        "programs the catalog doesn't name: {missing:?}"
    );
}
