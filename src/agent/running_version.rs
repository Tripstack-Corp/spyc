//! The version of an agent's process that runs, for `:pane-info` (#2889): never
//! that of the program installed now, which an update may have put there since.
//!
//! No program is started to ask it. Each agent's way of telling is its
//! [`AgentProfile::running_version`]: Claude Code's record of its process,
//! Codex's session file when this process began it, agy's status line. Failing
//! those, the path of the file the process runs, where it names a version
//! ([`in_path`]). What nothing tells is not known.

use std::path::Path;

use super::AgentProfile;

/// One process of an agent, and what may tell its version.
#[derive(Debug)]
pub struct AgentProcess<'a> {
    pub pid: u32,
    /// When it started, in seconds since the epoch: what says that a record is
    /// of this process and no earlier one's.
    pub started: u64,
    pub argv: &'a [String],
    /// The file it runs, where that can be read.
    pub exe: Option<&'a Path>,
    /// The tab's Claude Code home.
    pub claude_home: Option<&'a Path>,
    /// The tab's Codex home, and its conversation there.
    pub codex: Option<(&'a Path, &'a str)>,
    /// The version the tab's last status line gave, and when it came, in
    /// seconds since the epoch.
    pub statusline: Option<(&'a str, u64)>,
}

/// The longest version shown.
const AT_MOST: usize = 40;

/// `text` as a version, without the `v` some begin with: a digit first, then
/// letters, digits and `.-+_`, [`AT_MOST`] of them. Anything else a record
/// holds is none.
pub fn plain(text: &str) -> Option<&str> {
    let text = text.strip_prefix('v').unwrap_or(text);
    let held = |b: u8| b.is_ascii_alphanumeric() || b".-+_".contains(&b);
    let digit = text.starts_with(|c: char| c.is_ascii_digit());
    (digit && text.len() <= AT_MOST && text.bytes().all(held)).then_some(text)
}

/// The version of `process`, one of `profile`'s agent; `None` when it isn't known.
pub fn of(profile: &dyn AgentProfile, process: &AgentProcess<'_>) -> Option<String> {
    (profile.running_version(process))
        .and_then(|said| plain(&said).map(str::to_owned))
        .or_else(|| in_path(process.exe?, profile.binary()))
}

/// The version of `program` that `exe`, the path of the file it runs, names: a
/// whole component of three numbers (`22.1.0`, `v22.1.0`, `3.1.0-rc.1`) in a
/// directory of the program's own name, `versions` between them or not.
///
/// A directory of another name is another program's: what npm put under
/// `node/v22.1.0/lib/node_modules` has a version of its own, as has the `node`
/// inside some other tool's. Two that differ name none.
pub fn in_path(exe: &Path, program: &str) -> Option<String> {
    let parts: Vec<&str> = exe
        .iter()
        .map(std::ffi::OsStr::to_str)
        .collect::<Option<_>>()?;
    let mut found: Option<&str> = None;
    for (at, part) in parts.iter().enumerate() {
        let Some(version) = plain(part).filter(|v| semver::Version::parse(v).is_ok()) else {
            continue;
        };
        let mut above = parts[..at].iter().rev();
        let whose = above.find(|dir| !dir.eq_ignore_ascii_case("versions"));
        if !whose.is_some_and(|dir| is_of(dir, program)) || parts[at..].contains(&"node_modules") {
            continue;
        }
        if found.replace(version).is_some_and(|other| other != version) {
            return None;
        }
    }
    found.map(str::to_owned)
}

/// Whether the directory `dir` is named for `program`: the same name, or one of
/// them with a number after it (`python` and `python3.12`, `node@22` and `node`).
fn is_of(dir: &str, program: &str) -> bool {
    let name = |text: &str| text.replacen('@', "", 1).to_ascii_lowercase();
    let (dir, program) = (name(dir), name(program));
    let numbered = |long: &str, short: &str| {
        !short.is_empty()
            && (long.strip_prefix(short))
                .is_some_and(|rest| rest.bytes().all(|b| b.is_ascii_digit() || b == b'.'))
    };
    numbered(&dir, &program) || numbered(&program, &dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::profile_for;
    use crate::state::sessions::AgentKind;

    const STARTED: u64 = 1_790_000_000;

    fn process(pid: u32) -> AgentProcess<'static> {
        AgentProcess {
            pid,
            started: STARTED,
            argv: &[],
            exe: None,
            claude_home: None,
            codex: None,
            statusline: None,
        }
    }

    fn version(kind: AgentKind, process: &AgentProcess<'_>) -> Option<String> {
        of(profile_for(kind), process)
    }

    #[test]
    fn only_a_plain_version_is_one() {
        for (text, want) in [
            ("2.1.354", Some("2.1.354")),
            ("v22.1.0", Some("22.1.0")),
            ("3.1.0-rc.1+b5", Some("3.1.0-rc.1+b5")),
            ("", None),
            ("v", None),
            ("latest", None),
            ("2.1.354\u{1b}[2J", None),
            ("2.1\n9.9.9", None),
            ("2.1.354 beta", None),
            ("2.1.\u{202e}453", None),
        ] {
            assert_eq!(plain(text), want, "{text:?}");
        }
        assert_eq!(plain(&"1".repeat(AT_MOST)).map(str::len), Some(AT_MOST));
        assert_eq!(plain(&"1".repeat(AT_MOST + 1)), None, "a very long one");
    }

    #[test]
    fn a_path_names_a_version_only_in_the_programs_own_directory() {
        for (exe, program, want) in [
            ("/opt/node/v22.1.0/bin/node", "node", Some("22.1.0")),
            (
                "/opt/Cellar/node@22/22.1.0/bin/node",
                "node",
                Some("22.1.0"),
            ),
            (
                "/opt/Cellar/python@3.12/3.12.4/Frameworks/Python.framework/Versions/3.12/Python",
                "python3.12",
                Some("3.12.4"),
            ),
            (
                "/home/u/.local/share/claude/versions/2.1.354",
                "claude",
                Some("2.1.354"),
            ),
            (
                "/opt/Caskroom/codex/0.50.0/codex-x86_64",
                "codex",
                Some("0.50.0"),
            ),
            // None at all, or not a whole component of three numbers.
            ("/usr/bin/vim", "vim", None),
            ("/opt/node-v22.1.0/bin/node", "node", None),
            ("/opt/vim/91/bin/vim", "vim", None),
            ("/opt/vim/9.1/bin/vim", "vim", None),
            ("/srv/2026.11.05/bin/tool", "tool", None),
            // Another program's.
            ("/opt/node/v22.1.0/bin/codex", "codex", None),
            ("/opt/node-red/3.1.0/bin/node", "node", None),
            (
                "/opt/codex/1.0.0/lib/node_modules/codex/bin/codex",
                "codex",
                None,
            ),
            // Two that differ.
            ("/opt/node/20.0.0/node/22.1.0/bin/node", "node", None),
        ] {
            assert_eq!(in_path(Path::new(exe), program).as_deref(), want, "{exe}");
        }
    }

    /// The record is the process's own, never an earlier one's that had its
    /// number, and its version is shown only if it is one.
    #[test]
    fn claudes_version_is_its_record_of_this_process() {
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir(home.path().join("sessions")).unwrap();
        let record = |pid: u32, value: serde_json::Value| {
            let at = home.path().join(format!("sessions/{pid}.json"));
            std::fs::write(at, value.to_string()).unwrap();
        };
        let now = (STARTED + 1) * 1000;
        record(
            1,
            serde_json::json!({"startedAt": now, "version": "2.1.354"}),
        );
        let before = (STARTED - 3600) * 1000;
        record(
            2,
            serde_json::json!({"startedAt": before, "version": "2.1.300"}),
        );
        record(3, serde_json::json!({"startedAt": now}));
        record(
            4,
            serde_json::json!({"startedAt": now, "version": "2.1\u{1b}]0;x"}),
        );
        record(
            5,
            serde_json::json!({"startedAt": now, "version": "2".repeat(5000)}),
        );
        record(6, serde_json::json!({"startedAt": now, "version": 2.1}));
        let said = |pid| {
            let claude = AgentProcess {
                claude_home: Some(home.path()),
                ..process(pid)
            };
            version(AgentKind::Claude, &claude)
        };
        assert_eq!(said(1).as_deref(), Some("2.1.354"));
        for (pid, why) in [
            (2, "an earlier process's"),
            (3, "one that gives none"),
            (4, "control characters"),
            (5, "a very long one"),
            (6, "a number"),
            (7, "no record"),
        ] {
            assert_eq!(said(pid), None, "{why}");
        }
        assert_eq!(version(AgentKind::Claude, &process(1)), None, "no home");
    }

    /// Without a record, the file it runs may name it, as Claude's own
    /// installers place it.
    #[test]
    fn claudes_path_tells_its_version_when_no_record_does() {
        for exe in [
            "/opt/Claude/claude-code/2.1.354/0123abcd/claude.app/Contents/MacOS/claude",
            "/home/u/.local/share/claude/versions/2.1.354",
        ] {
            let claude = AgentProcess {
                exe: Some(Path::new(exe)),
                ..process(1)
            };
            let said = version(AgentKind::Claude, &claude);
            assert_eq!(said.as_deref(), Some("2.1.354"), "{exe}");
        }
    }

    const THREAD: &str = "019e8b21-9e7c-7553-a118-d1cdada7d1a6";

    /// A Codex home whose one conversation began `after` seconds from the
    /// process's start, by a codex of `by`.
    fn codex_home(after: i64, by: &serde_json::Value) -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        let day = home.path().join("sessions/2026/09/21");
        std::fs::create_dir_all(&day).unwrap();
        let began = i64::try_from(STARTED).unwrap() + after;
        let began = jiff::Timestamp::from_second(began).unwrap().to_string();
        let meta = serde_json::json!({"type": "session_meta", "payload": {
            "id": THREAD, "cwd": "/work", "timestamp": began, "cli_version": by}});
        let name = format!("rollout-2026-09-21T00-00-00-{THREAD}.jsonl");
        std::fs::write(day.join(name), format!("{meta}\n")).unwrap();
        home
    }

    /// The first record of a conversation names the codex that began it: this
    /// process only when it began with it.
    #[test]
    fn codexs_version_is_that_of_a_conversation_it_began() {
        let said = |home: &tempfile::TempDir, argv: &[String]| {
            let codex = AgentProcess {
                argv,
                codex: Some((home.path(), THREAD)),
                ..process(1)
            };
            version(AgentKind::Codex, &codex)
        };
        let alone = ["codex".to_string(), "--no-daemon".to_string()];
        let by = serde_json::json!("0.50.0");
        assert_eq!(said(&codex_home(3, &by), &alone).as_deref(), Some("0.50.0"));
        for (after, why) in [
            (-86_400, "resumed: begun by an earlier codex"),
            (3600, "begun later, maybe by another codex"),
        ] {
            assert_eq!(said(&codex_home(after, &by), &alone), None, "{why}");
        }
        let hostile = serde_json::json!("0.50\u{7}");
        assert_eq!(said(&codex_home(3, &hostile), &alone), None, "hostile");
        let shared = ["codex".to_string()];
        assert_eq!(
            said(&codex_home(3, &by), &shared),
            None,
            "the shared daemon, another process, may have begun it"
        );
    }

    /// A conversation's file that is a pipe, or whose first line has no end in
    /// sight, tells nothing, and nothing waits for it.
    #[test]
    fn a_conversation_that_is_no_plain_file_tells_no_version() {
        use crate::fork_lock::Fork;
        let by = serde_json::json!("0.50.0");
        let home = codex_home(3, &by);
        let day = home.path().join("sessions/2026/09/21");
        let at = day.join(format!("rollout-2026-09-21T00-00-00-{THREAD}.jsonl"));
        let meta = std::fs::read_to_string(&at).unwrap();
        let said =
            || crate::state::codex_transcript::version_begun_with(home.path(), THREAD, STARTED);
        assert_eq!(said().as_deref(), Some("0.50.0"));
        let long = " ".repeat(5 * 1024 * 1024);
        std::fs::write(&at, format!("{}{long}\n", meta.trim_end())).unwrap();
        assert_eq!(said(), None, "a huge first line");
        std::fs::remove_file(&at).unwrap();
        let made = std::process::Command::new("mkfifo").arg(&at).fork_status();
        assert!(made.expect("run mkfifo").success());
        let (tx, rx) = std::sync::mpsc::channel();
        let of = home.path().to_path_buf();
        std::thread::spawn(move || {
            let said = crate::state::codex_transcript::version_begun_with(&of, THREAD, STARTED);
            tx.send(said)
        });
        let mut patience = crate::patience::Patience::new("the pipe to be refused");
        let said = loop {
            if let Ok(said) = rx.try_recv() {
                break said;
            }
            patience.tick(|| "still reading the pipe".to_owned());
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        assert_eq!(said, None, "a pipe");
    }

    /// A status line that came before this process started is another's.
    #[test]
    fn agys_version_is_its_own_status_lines() {
        let said = |at: u64| {
            let agy = AgentProcess {
                statusline: Some(("1.5.14", at)),
                ..process(1)
            };
            version(AgentKind::Agy, &agy)
        };
        assert_eq!(said(STARTED + 9).as_deref(), Some("1.5.14"));
        assert_eq!(said(STARTED - 9), None, "an earlier agy's");
        assert_eq!(version(AgentKind::Agy, &process(1)), None, "none came");
    }

    #[test]
    fn nothing_tells_zots_but_its_path() {
        assert_eq!(version(AgentKind::Zot, &process(1)), None);
        let zot = AgentProcess {
            exe: Some(Path::new("/opt/zot/0.9.1/bin/zot")),
            ..process(1)
        };
        assert_eq!(version(AgentKind::Zot, &zot).as_deref(), Some("0.9.1"));
    }
}
