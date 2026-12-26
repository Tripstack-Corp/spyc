//! Bounded home metadata captured after the pane shell has loaded its rc.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::io::Read;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;

const MAX_RECORD_BYTES: u64 = 64 * 1024;

/// Only the home variables, never the full environment or command arguments.
#[derive(Clone, Debug, Default)]
pub struct LaunchEnvironment {
    pub home: Option<OsString>,
    pub codex_home: Option<OsString>,
    /// `None` when the shell left it unset or empty.
    pub claude_config_dir: Option<OsString>,
}

impl LaunchEnvironment {
    /// Incomplete, missing or oversized records stay unbound; no process-env fallback.
    pub fn read(path: &Path) -> Option<Self> {
        crate::reads_here::reading();
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .ok()?
            .take(MAX_RECORD_BYTES + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() as u64 > MAX_RECORD_BYTES {
            return None;
        }
        let fields: Vec<_> = bytes.split(|&byte| byte == 0).collect();
        let [home, codex_home, claude_config_dir, end] = fields.as_slice() else {
            return None;
        };
        if !end.is_empty() {
            return None;
        }
        Some(Self {
            home: (!home.is_empty()).then(|| OsString::from_vec(home.to_vec())),
            codex_home: Some(OsString::from_vec(codex_home.to_vec())),
            claude_config_dir: (!claude_config_dir.is_empty())
                .then(|| OsString::from_vec(claude_config_dir.to_vec())),
        })
    }

    /// The same variables of the pane program `program`, read from the process
    /// itself: for one another spyc started, whose record went with that spyc
    /// (#2479). `None` when that process has gone, when the system doesn't show
    /// its environment (macOS hides that of its own programs, such as `sh`),
    /// and while the pane's shell still runs its rc, before the program itself
    /// has them.
    pub fn of_program(program: super::jar::JarProcess) -> Option<Self> {
        use crate::proc_group::{Saved, saved_exactly};
        use sysinfo_crate::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
        let pid = Pid::from_u32(program.pid);
        let mut sys = System::new();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            true,
            ProcessRefreshKind::nothing()
                .with_environ(UpdateKind::Always)
                .with_cmd(UpdateKind::Always),
        );
        let process = sys.process(pid)?;
        // Asked after the read, which was then of that process and no later one.
        if saved_exactly(program.pid, program.started, program.exact) != Saved::Ours {
            return None;
        }
        let in_the_shell = |arg: &OsString| arg.to_string_lossy().contains(CODEX_HOME_IN_SHELL);
        if process.environ().is_empty() || process.cmd().iter().any(in_the_shell) {
            return None;
        }
        let value = |name: &str| {
            process.environ().iter().find_map(|entry| {
                let value = entry.as_bytes().strip_prefix(name.as_bytes())?;
                Some(OsString::from_vec(value.strip_prefix(b"=")?.to_vec()))
            })
        };
        Some(Self {
            home: value("HOME").filter(|home| !home.is_empty()),
            codex_home: value("CODEX_HOME"),
            claude_config_dir: value("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty()),
        })
    }
}

/// How [`prepare`]'s prefix names `CODEX_HOME`: only the pane's shell has it
/// among its arguments, never the program it goes on to run.
const CODEX_HOME_IN_SHELL: &str = "\"${CODEX_HOME-}\"";

/// Directory ownership prevents a late shell from recreating a closed pane's record.
pub struct RecordFile {
    file: tempfile::NamedTempFile,
    _dir: tempfile::TempDir,
}

impl RecordFile {
    pub fn path(&self) -> &Path {
        self.file.path()
    }
}

/// Prefix the shell's command after rc loading while retaining its original exec.
/// Explicit per-pane home values outrank rc values, preserving restore/fork identity.
/// The private file stays owned by the host and disappears when its pane closes.
pub fn prepare(args: &mut [String], env: &[(&str, &str)]) -> anyhow::Result<RecordFile> {
    let dir = crate::state::private::temp_dir("spyc-launch-")?;
    let record = tempfile::NamedTempFile::new_in(dir.path())?;
    let path = record
        .path()
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("launch metadata path is not UTF-8"))?;
    let mut prefix = String::new();
    for &(key, value) in env {
        if matches!(key, "HOME" | "CODEX_HOME") {
            let _ = write!(
                prefix,
                "export {key}={}; ",
                crate::shell::shell_quote(value)
            );
        }
    }
    let _ = write!(
        prefix,
        "command printf '%s\\0%s\\0%s\\0' \"${{HOME-}}\" {CODEX_HOME_IN_SHELL} \"${{CLAUDE_CONFIG_DIR-}}\" > {}; ",
        crate::shell::shell_quote(path)
    );
    let command = args
        .last_mut()
        .ok_or_else(|| anyhow::anyhow!("launch metadata needs a shell command"))?;
    *command = format!("{prefix}{command}");
    Ok(RecordFile {
        file: record,
        _dir: dir,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fork_lock::Fork;
    use std::os::unix::fs::PermissionsExt;

    /// A complete record is `HOME`, `CODEX_HOME` and `CLAUDE_CONFIG_DIR`, each
    /// ended by a NUL.
    #[test]
    fn incomplete_and_oversized_launch_records_never_supply_a_home() {
        let tmp = tempfile::NamedTempFile::new().unwrap();
        for body in [
            b"/home\0unfinished".to_vec(),
            b"/home\0/custom\0".to_vec(),
            b"/home\0/custom\0extra".to_vec(),
            b"/home\0/custom\0/claude\0extra".to_vec(),
            {
                let mut bytes = b"/home\0".to_vec();
                bytes.extend(vec![b'x'; MAX_RECORD_BYTES as usize]);
                bytes.push(0);
                bytes
            },
        ] {
            std::fs::write(tmp.path(), body).unwrap();
            assert!(LaunchEnvironment::read(tmp.path()).is_none());
        }
        std::fs::write(tmp.path(), b"/home\0/custom\0/claude\0").unwrap();
        let env = LaunchEnvironment::read(tmp.path()).unwrap();
        assert_eq!(env.home.as_deref(), Some(std::ffi::OsStr::new("/home")));
        assert_eq!(
            env.codex_home.as_deref(),
            Some(std::ffi::OsStr::new("/custom"))
        );
    }
    /// A program with `env`, and `arg` among its arguments, that runs until its
    /// input ends. It isn't the system's, whose environment macOS hides.
    fn runs_with(env: &[(&str, &str)], arg: Option<&str>) -> std::process::Child {
        use std::io::BufRead as _;
        let words = crate::pane::jar::test_dir::waits_for_its_input();
        let mut child = std::process::Command::new(&words[0])
            .args(&words[1..])
            .args(arg)
            .envs(env.iter().copied())
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .fork_spawn()
            .expect("a program starts");
        // It runs once it says so.
        let out = child.stdout.as_mut().expect("its output");
        let mut said = String::new();
        std::io::BufReader::new(out)
            .read_line(&mut said)
            .expect("it says something");
        child
    }

    fn ended(mut child: std::process::Child) {
        let _ = child.kill();
        let _ = child.wait();
    }

    /// A running program's home is read from the program, and only once the
    /// pane's shell has become it: an rc may still set another.
    #[test]
    fn a_running_programs_homes_are_its_own_never_its_shells() {
        use crate::pane::jar::process_of;
        let homes = [("CODEX_HOME", "/custom"), ("HOME", "/home")];
        let read_of = |arg: Option<&str>| {
            let child = runs_with(&homes, arg);
            let program = process_of(child.id()).expect("the program runs");
            let read = LaunchEnvironment::of_program(program);
            ended(child);
            (read, program)
        };
        // The pane's shell is told by its arguments, the prefix among them.
        let (read, _) = read_of(Some(CODEX_HOME_IN_SHELL));
        assert!(
            read.is_none(),
            "the shell's own, before the program: {read:?}"
        );

        let (read, program) = read_of(None);
        let read = read.expect("this user's program shows its environment");
        assert_eq!(read.codex_home, Some("/custom".into()));
        assert_eq!(read.home, Some("/home".into()));
        assert!(
            LaunchEnvironment::of_program(program).is_none(),
            "it has gone"
        );
    }

    /// Nor from a later process that has the program's pid.
    #[test]
    fn another_process_with_the_programs_pid_shows_no_homes() {
        use crate::pane::jar::{JarProcess, process_of};
        let child = runs_with(&[("CODEX_HOME", "/anothers")], None);
        let runs = process_of(child.id()).expect("it runs");
        let earlier = JarProcess {
            started: runs.started - 1000,
            exact: crate::proc_group::Exact::default(),
            ..runs
        };
        let (its, earliers) = (
            LaunchEnvironment::of_program(runs),
            LaunchEnvironment::of_program(earlier),
        );
        ended(child);
        assert!(its.is_some(), "premise: the process shows its homes");
        assert!(earliers.is_none(), "a later process's: {earliers:?}");
    }

    #[test]
    fn closed_launch_records_cannot_be_recreated_by_a_late_shell() {
        let mut args = vec!["-c".to_string(), "true".to_string()];
        let record = prepare(&mut args, &[]).unwrap();
        let path = record.path().to_path_buf();
        let parent = path.parent().unwrap().to_path_buf();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::metadata(&parent).unwrap().permissions().mode() & 0o777,
            0o700
        );
        drop(record);
        assert!(!parent.exists());
        let _ = std::process::Command::new("/bin/sh")
            .args(args)
            .stderr(std::process::Stdio::null())
            .fork_status()
            .unwrap();
        assert!(
            !path.exists(),
            "the late shell cannot leave an orphaned record"
        );
    }
}
