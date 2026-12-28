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

/// A `spyc` skill the user wrote, and one of spyc's that they edited, stay as
/// they are, whichever agent's; the others are installed.
#[test]
fn a_skill_of_the_users_own_is_kept_and_named() {
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    let config = root.join("cfg");
    let own = config.join("skills/spyc");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::write(own.join("SKILL.md"), "my own words").unwrap();

    let said = install(&root, Some(&config));
    let codex = root.join("home/.codex/skills/spyc");
    assert!(codex.join("references/git.md").is_file(), "{said}");
    std::fs::write(codex.join("references/git.md"), "my edit").unwrap();

    let again = install(&root, Some(&config));
    for (agent, dir, file, words, said) in [
        ("claude", &own, "SKILL.md", "my own words", &said),
        ("codex", &codex, "references/git.md", "my edit", &again),
    ] {
        let kept = std::fs::read_to_string(dir.join(file)).unwrap();
        assert_eq!(kept, words, "{said}");
        let line = said
            .lines()
            .find(|line| line.contains(&dir.display().to_string()))
            .unwrap_or_else(|| panic!("{dir:?} isn't named: {said}"));
        assert!(
            line.contains("leaves it as it is")
                && line.contains(&format!("`:skill update replace {agent}`")),
            "{line}"
        );
    }
    assert!(!own.join("references").exists(), "nothing is put beside it");
}

/// A `CLAUDE_CONFIG_DIR` that isn't absolute names no one folder: that is said
/// as why there is no copy for Claude Code, and why an older one is left.
#[test]
fn a_relative_configuration_folder_is_named_as_the_reason() {
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    install(&root, None);
    let said = install(&root, Some(Path::new("cfg")));
    assert!(!root.join("cfg").exists(), "{said}");
    let why = "CLAUDE_CONFIG_DIR isn't an absolute path";
    assert!(
        said.lines()
            .any(|line| line.starts_with("claude: ") && line.contains(why)),
        "{said}"
    );
    let left = root.join("home/.claude/skills/spyc").display().to_string();
    assert!(
        said.lines()
            .any(|line| line.contains(&left) && line.contains(why)),
        "{said}"
    );
}
