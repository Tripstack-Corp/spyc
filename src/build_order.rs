//! Which of two spyc builds is the newer, by the semver of their versions
//! (H4, #1439).
//!
//! An install that is another file is not therefore a newer spyc. Since `spyc-jar` takes spyc's version in lockstep, a jar's `jar`
//! field orders the same way. Two builds of one version (`-CURRENT` builds
//! from different commits) are neither newer nor older.

use std::cmp::Ordering;
use std::path::Path;
use std::time::Duration;

/// How long a spyc may take to say its version: a first run of a new binary
/// waits on the system's scan of it.
pub const VERSION_WAIT: Duration = Duration::from_secs(30);

/// The version `said` names: its first word that parses as one, as in
/// `spyc 3.0.0 (abc1234)` or a jar's `3.0.0 /path/to/spyc-jar`.
pub fn version_in(said: &str) -> Option<semver::Version> {
    said.split_whitespace()
        .find_map(|word| semver::Version::parse(word).ok())
}

/// This build's version, as Cargo has it, to order against another build's.
/// An rc and its release order the same way against every other version.
pub const fn this_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// How the build that says `other` stands to `this`: `Greater` when it is
/// the newer. `None` when either names no version.
pub fn order(this: &str, other: &str) -> Option<Ordering> {
    Some(version_in(other)?.cmp_precedence(&version_in(this)?))
}

/// Whether the build that says `other` is older than this one.
pub fn older_than_this(other: &str) -> bool {
    order(this_version(), other) == Some(Ordering::Less)
}

/// Whether the build that says `other` is newer than this one.
pub fn newer_than_this(other: &str) -> bool {
    order(this_version(), other) == Some(Ordering::Greater)
}

/// Why a spyc binary asked something gave no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unanswered {
    /// It didn't answer within the wait: nothing is known of what it would
    /// have said, so nothing is kept of it.
    Late(Duration),
    /// It ran and gave no answer, or didn't run, and why.
    Failed(String),
}

impl std::fmt::Display for Unanswered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Late(wait) => write!(f, "it didn't say within {} s", wait.as_secs()),
            Self::Failed(why) => f.write_str(why),
        }
    }
}

/// What the spyc at `path` prints for `arg`, waited for no longer than
/// `wait`. Blocks: never on the loop.
pub fn ask_binary(path: &Path, arg: &str, wait: Duration) -> Result<String, Unanswered> {
    use std::io::{Read as _, Seek as _};
    let failed = |what: &str, e: std::io::Error| Unanswered::Failed(format!("{what}: {e}"));
    // A file, not a pipe: a spawn on another thread may inherit a pipe's
    // write end, and a read of it would wait for that process too.
    let mut out = tempfile::tempfile().map_err(|e| failed("no file for its answer", e))?;
    let to = out
        .try_clone()
        .map_err(|e| failed("no file for its answer", e))?;
    let mut child = std::process::Command::new(path)
        .arg(arg)
        .stdin(std::process::Stdio::null())
        .stdout(to)
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| failed("it didn't run", e))?;
    let until = std::time::Instant::now() + wait;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(None) | Err(_) => {
                // Ours, started above and not reaped: its pid is still its own.
                let _ = child.kill();
                let _ = child.wait();
                return Err(Unanswered::Late(wait));
            }
        }
    }
    let mut said = String::new();
    out.rewind()
        .and_then(|()| out.read_to_string(&mut said))
        .map_err(|e| failed("its answer couldn't be read", e))?;
    Ok(said)
}

/// What the spyc at `path` says its version is (`--version`), waited for no
/// longer than `wait`; why not, when it says none. Blocks: never on the loop.
pub fn version_of_binary(path: &Path, wait: Duration) -> Result<String, Unanswered> {
    let said = ask_binary(path, "--version", wait)?;
    version_in(&said)
        .map(|v| v.to_string())
        .ok_or_else(|| Unanswered::Failed(format!("it named no version: {:?}", said.trim())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_order_by_semver_and_one_version_is_neither() {
        let o = |this, other| order(this, other);
        assert_eq!(o("3.0.0", "spyc 3.0.1 (abc)"), Some(Ordering::Greater));
        assert_eq!(
            o("3.0.1 (abc)", "3.0.0 /bin/spyc-jar"),
            Some(Ordering::Less)
        );
        assert_eq!(o("3.0.0-rc.2", "3.0.0"), Some(Ordering::Greater));
        assert_eq!(o("3.0.0-rc.10", "3.0.0-rc.9"), Some(Ordering::Less));
        assert_eq!(
            o("3.1.0-CURRENT (aaa)", "3.1.0-CURRENT (bbb)"),
            Some(Ordering::Equal)
        );
        assert_eq!(o("3.0.0", "spyc"), None);
        assert!(
            version_in(this_version()).is_some(),
            "Cargo's version is semver"
        );
    }

    #[test]
    fn a_binary_says_its_version_or_why_not() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let script = |name: &str, body: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        let said = |p: &std::path::Path| version_of_binary(p, VERSION_WAIT);
        assert_eq!(
            said(&script("old", "echo 'spyc 0.0.1 (0000000)'")),
            Ok("0.0.1".into())
        );
        assert!(
            said(&script("mute", "echo spyc")).is_err_and(|e| e.to_string().contains("no version"))
        );
        assert!(
            said(&dir.path().join("missing")).is_err_and(|e| e.to_string().contains("didn't run"))
        );
        let slow = script("slow", "exec sleep 30");
        assert_eq!(
            version_of_binary(&slow, Duration::from_millis(200)),
            Err(Unanswered::Late(Duration::from_millis(200))),
            "a bound passed is late, not \"no version\""
        );
    }
}
