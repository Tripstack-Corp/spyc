//! What a program that has ended left running (#1937), told by more than its
//! ids: once the program has gone, another's group may have them (#2048). Its
//! processes carry its environment, and a tab's program is given a variable
//! that names that tab's jar, or the tab, and no other's. One whose
//! environment doesn't read, as macOS hides that of its own programs, or that
//! dropped the variable, is not told of.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt as _;

use super::Exact;

/// Each process in the session or group the ended program at `pid`, started at
/// `started` and `exact`, led, whose environment gives `name` the `value` that
/// program's did: its pid and its command line, read from it together.
pub fn left_running(
    (pid, started, exact): (u32, u64, Exact),
    (name, value): (&str, &OsStr),
) -> Vec<(u32, Option<String>)> {
    use sysinfo_crate::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let left: Vec<Pid> = (super::left_of_exactly(pid, started, exact).pids.into_iter())
        .map(Pid::from_u32)
        .collect();
    if left.is_empty() {
        return Vec::new();
    }
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&left),
        true,
        ProcessRefreshKind::nothing()
            .with_environ(UpdateKind::Always)
            .with_cmd(UpdateKind::Always),
    );
    let given = |entry: &OsStr| {
        let value_of = entry.as_bytes().strip_prefix(name.as_bytes());
        value_of.and_then(|v| v.strip_prefix(b"=")) == Some(value.as_bytes())
    };
    (left.iter())
        .filter_map(|pid| Some((pid.as_u32(), sys.process(*pid)?)))
        .filter(|(_, process)| process.environ().iter().any(|entry| given(entry)))
        .map(|(pid, process)| (pid, Some(super::read_argv(process).join(" "))))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fork_lock::Fork;
    use std::io::BufRead as _;
    use std::os::unix::process::CommandExt as _;

    /// Of a group, only what carries the program's own variable is told of.
    #[test]
    fn a_process_is_the_programs_only_by_its_environment() {
        let words = crate::pane::jar::test_dir::waits_for_its_input();
        let mut child = std::process::Command::new(&words[0])
            .args(&words[1..])
            .env("SPYC_JAR_SOCKET", "/its/own.sock")
            .process_group(0)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .fork_spawn()
            .expect("a program starts");
        let mut said = String::new();
        std::io::BufReader::new(child.stdout.as_mut().expect("its output"))
            .read_line(&mut said)
            .expect("it runs");
        let program = crate::pane::jar::process_of(child.id()).expect("it runs");
        let ids = (program.pid, program.started, program.exact);
        let of = |name, value: &str| left_running(ids, (name, OsStr::new(value)));
        let its = of("SPYC_JAR_SOCKET", "/its/own.sock");
        let others = [
            of("SPYC_JAR_SOCKET", "/its/own.soc"),
            of("SPYC_JAR_SOCKET", "/anothers.sock"),
            of("SPYC_JAR", "/its/own.sock"),
        ];
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(its, [(child.id(), Some(words.join(" ")))]);
        assert_eq!(others, [const { Vec::new() }; 3]);
    }
}
