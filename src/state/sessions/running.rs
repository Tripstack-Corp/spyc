//! Claude Code's own record of each of its running processes,
//! `sessions/PID.json` in its home: which conversation the process has now and
//! which version of Claude Code it is.

use std::io::Read;
use std::path::Path;

use super::is_uuid;
use crate::state::agy_transcript::open_regular_file;

/// The record under `home` of the claude whose process is `pid`. `None` for no
/// such claude, or a record of one from before `since` (epoch secs), whose
/// number another process has now.
fn record(home: &Path, pid: u32, since: u64) -> Option<serde_json::Value> {
    /// The two starts are told by different clocks, in whole seconds.
    const SKEW_SECS: u64 = 5;
    /// Far more than a record holds. One cut here is no JSON, so none.
    const MAX_BYTES: u64 = 1024 * 1024;
    crate::reads_here::reading();
    let file = open_regular_file(&home.join(format!("sessions/{pid}.json")))?;
    let mut record = String::new();
    file.take(MAX_BYTES).read_to_string(&mut record).ok()?;
    let record: serde_json::Value = serde_json::from_str(&record).ok()?;
    let started = record["startedAt"].as_u64()? / 1000;
    (started + SKEW_SECS >= since).then_some(record)
}

/// The conversation that the claude whose process is `pid` has now, by its own
/// record under `home`, which it keeps up as `/clear` and `/resume` change it.
/// `since` is when the process started, or the tab's own start before it.
pub fn running_claude_session(home: &Path, pid: u32, since: u64) -> Option<String> {
    let record = record(home, pid, since)?;
    let id = record["sessionId"].as_str().filter(|id| is_uuid(id))?;
    Some(id.to_owned())
}

/// The version that the claude whose process is `pid` says it is, as its record
/// holds it: unchecked text. `since` is when the process started.
pub fn running_claude_version(home: &Path, pid: u32, since: u64) -> Option<String> {
    Some(record(home, pid, since)?["version"].as_str()?.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fork_lock::Fork;

    const STARTED: u64 = 1_790_000_000;

    fn home_with(record: &str) -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir(home.path().join("sessions")).unwrap();
        std::fs::write(home.path().join("sessions/7.json"), record).unwrap();
        home
    }

    fn json(padding: usize) -> String {
        let pad = "x".repeat(padding);
        serde_json::json!({"startedAt": STARTED * 1000, "version": "2.1.354", "pad": pad})
            .to_string()
    }

    /// A record is a few hundred bytes: a file far longer is none, and isn't
    /// read to its end.
    #[test]
    fn a_huge_record_is_none() {
        let said = |padding| running_claude_version(home_with(&json(padding)).path(), 7, STARTED);
        assert_eq!(said(1000).as_deref(), Some("2.1.354"));
        assert_eq!(said(4 * 1024 * 1024), None);
    }

    /// A pipe in a record's place is none, and nothing waits for its writer.
    #[test]
    fn a_pipe_is_no_record_and_isnt_waited_on() {
        let home = home_with("");
        let at = home.path().join("sessions/7.json");
        std::fs::remove_file(&at).unwrap();
        let made = std::process::Command::new("mkfifo").arg(&at).fork_status();
        assert!(made.expect("run mkfifo").success());
        let (tx, rx) = std::sync::mpsc::channel();
        let home_at = home.path().to_path_buf();
        std::thread::spawn(move || tx.send(running_claude_version(&home_at, 7, STARTED)));
        let mut patience = crate::patience::Patience::new("the record to be refused");
        let said = loop {
            if let Ok(said) = rx.try_recv() {
                break said;
            }
            patience.tick(|| "still reading the pipe".to_owned());
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        assert_eq!(said, None);
    }
}
