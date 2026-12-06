#![allow(dead_code)]

//! Ending what a test started in a jar, however the test ends: a jar a test
//! drops, or unwinds past in a panic, takes with it every process group its
//! children lead, its program's among them, whether or not the test learned
//! the program's pid. A program that ignores the hangup its terminal's end
//! sends outlives its jar else. One file for every test crate, as
//! `crate::patience` is: the library's tests reach it as `crate::test_jars`,
//! an integration test includes it with
//! `#[path = "../src/test_jars.rs"] mod test_jars;`. Each crate uses only
//! some of it.

use std::process::Child;

use rustix::process::{Pid, Signal, kill_process_group};

/// The process groups the children of `parent` lead: a jar's program leads
/// its own, its terminal's session, and so does each helper an upgrade
/// starts.
pub fn groups_its_children_lead(parent: u32) -> Vec<Pid> {
    ps_says(&["-A", "-o", "pid=,ppid=,pgid="])
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace().map(|w| w.parse::<u32>().ok());
            let (pid, ppid, pgid) = (fields.next()??, fields.next()??, fields.next()??);
            (ppid == parent && pgid == pid)
                .then(|| i32::try_from(pid).ok().and_then(Pid::from_raw))
                .flatten()
        })
        .collect()
}

/// What `ps` says given `args`, read from a file: a pipe's reader waits
/// for its end, which a child another thread spawns meanwhile can hold.
fn ps_says(args: &[&str]) -> String {
    use std::io::{Read, Seek};
    let Ok(mut out) = tempfile::tempfile() else {
        return String::new();
    };
    let Ok(to) = out.try_clone() else {
        return String::new();
    };
    let ran = std::process::Command::new("ps")
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(to)
        .stderr(std::process::Stdio::null())
        .status();
    let mut said = String::new();
    if ran.is_ok() && out.rewind().is_ok() {
        let _ = out.read_to_string(&mut said);
    }
    said
}

/// End `jar`, every process group its children lead, and `program`'s
/// group when the test learned it. The jar goes first, so it starts nothing
/// more; a stopped group is continued so it takes the kill. A jar already
/// ended has no children left to find, so only `program` is ended then.
pub fn end_jar(jar: &mut Child, program: Option<u32>) {
    let mut groups = match jar.try_wait() {
        Ok(None) => groups_its_children_lead(jar.id()),
        _ => Vec::new(),
    };
    groups.extend(
        program
            .and_then(|p| i32::try_from(p).ok())
            .and_then(Pid::from_raw),
    );
    let _ = jar.kill();
    let _ = jar.wait();
    for group in groups {
        let _ = kill_process_group(group, Signal::CONT);
        let _ = kill_process_group(group, Signal::KILL);
    }
}

/// A jar a test started itself, ended with [`end_jar`] when the test is,
/// passing or not.
pub struct Ending(pub Child);

impl Drop for Ending {
    fn drop(&mut self) {
        end_jar(&mut self.0, None);
    }
}
