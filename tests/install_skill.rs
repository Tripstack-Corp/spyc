#![cfg(unix)]
//! `spyc --install-skill` puts Claude Code's copy where Claude Code reads it.
// Helpers outside `#[test]` fns, where `.config/clippy.toml`'s test allowance stops.
#![allow(clippy::unwrap_used)]

use std::path::Path;

#[path = "../src/fork_lock.rs"]
mod fork_lock;
#[path = "../src/running.rs"]
mod running;
#[path = "../src/test_jars.rs"]
mod test_jars;
use fork_lock::Fork;

/// What `spyc --install-skill` says, run in `root` with `claude` as its
/// `CLAUDE_CONFIG_DIR`.
fn install(root: &Path, claude: Option<&Path>) -> String {
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let mut spyc = std::process::Command::new(env!("CARGO_BIN_EXE_spyc"));
    spyc.arg("--install-skill")
        .current_dir(root)
        .env_clear()
        .env(test_jars::LIFELINE, test_jars::lifeline())
        .env("HOME", &home)
        .env("XDG_STATE_HOME", root.join("state"))
        .env("XDG_RUNTIME_DIR", root.join("run"))
        .env("TMPDIR", root)
        .env("PATH", "/usr/bin:/bin")
        .env("TERM", "dumb");
    if let Some(dir) = claude {
        spyc.env("CLAUDE_CONFIG_DIR", dir);
    }
    let out = spyc.fork_output().unwrap();
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{said}");
    said
}

/// Claude Code with `CLAUDE_CONFIG_DIR` set reads its skills in that folder
/// alone. A copy an earlier spyc left in `~/.claude` stays, and is named.
#[test]
fn claudes_copy_goes_to_its_configuration_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    let before = root.join("home/.claude/skills/spyc");
    let left = before.display().to_string();

    let said = install(&root, None);
    assert!(before.join("SKILL.md").is_file(), "{said}");
    std::fs::write(before.join("SKILL.md"), "as it was left").unwrap();

    let moved = root.join("elsewhere");
    let said = install(&root, Some(&moved));
    assert!(moved.join("skills/spyc/SKILL.md").is_file(), "{said}");
    let kept = std::fs::read_to_string(before.join("SKILL.md")).unwrap();
    assert_eq!(kept, "as it was left", "{said}");
    assert!(
        said.contains(&left),
        "the copy left there isn't named: {said}"
    );

    // A folder that is `~/.claude` by another name holds no second copy.
    let link = root.join("link");
    std::os::unix::fs::symlink(root.join("home/.claude"), &link).unwrap();
    let said = install(&root, Some(&link));
    assert!(
        !said.contains(&left),
        "its own copy is named as left: {said}"
    );
}
