//! Every folder and file spyc makes in its state root, or in a temp folder of
//! its own, goes through [`crate::fs::private`]; every read of a state file
//! does too. A plain `create_dir_all`, `File::create` or `fs::write`
//! takes the umask's mode, `0755`/`0644` at the usual `022`, and a plain read
//! follows a planted link.

use std::path::Path;

/// The modules that make folders or files in the state root or a temp folder.
const WRITERS: &[&str] = &[
    "state/mod.rs",
    "state/frecency.rs",
    "state/harpoon.rs",
    "state/history.rs",
    "state/learned.rs",
    "state/marks.rs",
    "state/pager_positions.rs",
    "state/skill_prompt.rs",
    "state/tab_consent.rs",
    "state/wiring_consent.rs",
    "state/inventory.rs",
    "state/graveyard.rs",
    "state/sessions/mod.rs",
    "context.rs",
    "mcp/mod.rs",
    "mcp/server.rs",
    "stderr_capture.rs",
    "archive/read/mod.rs",
    "app/archive/edits.rs",
    "app/archive/screen.rs",
    "app/archive/writes.rs",
    "app/tasks.rs",
    "app/worktree_clean.rs",
    "ui/pager/construct.rs",
];

/// Split so these literals can't trip their own scan.
const MAKES: &[&str] = &[
    concat!("create_dir_all", "("),
    concat!("File::", "create("),
    concat!("fs::", "write("),
    concat!("copy_", "atomic("),
    concat!("tempdir", "()"),
];

/// Writes that are not into spyc's own folders, each with why.
const ALLOWED: &[(&str, &str, &str)] = &[
    (
        "state/graveyard.rs",
        concat!("create_dir_all", "(dest_dir)"),
        "a restore writes into the user's chosen folder",
    ),
    (
        "state/inventory.rs",
        concat!("File::", "create(&dst)"),
        "a put writes into the user's chosen folder",
    ),
    (
        "state/mod.rs",
        concat!("create_dir_all", "(&dir).ok()?;\n    std::fs::OpenOptions"),
        "the non-unix fallback, which has no modes",
    ),
];

/// The modules whose every read is of a state file. `state/sessions/mod.rs`
/// reads agents' own files too; its one read of a saved session has tests.
const READERS: &[&str] = &[
    "mcp/readers.rs",
    "mcp/server.rs",
    "state/frecency.rs",
    "state/graveyard.rs",
    "state/harpoon.rs",
    "state/health.rs",
    "state/history.rs",
    "state/inventory.rs",
    "state/learned.rs",
    "state/marks.rs",
    "state/pager_positions.rs",
    "state/skill_prompt.rs",
    "state/tab_consent.rs",
    "state/wiring_consent.rs",
];

const READS: &str = concat!("fs::read_to", "_string(");

/// `rel`'s production code, less the allowed sites. A line with `.unwrap()`
/// is a test's, as production code has none; it finds the tests of a
/// `pub(super) mod` that `production_half` keeps.
fn production(rel: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(rel);
    let text = std::fs::read_to_string(&path).expect("the module is there");
    let mut production = crate::guard_support::production_half(&text);
    for (file, site, _) in ALLOWED {
        if *file == rel {
            production = production.replace(site, "");
        }
    }
    production
        .lines()
        .map(|line| if line.contains(".unwrap()") { "" } else { line })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn state_folders_and_files_are_made_and_read_only_through_fs_private() {
    let mut offenders = Vec::new();
    let mut checked = 0;
    for rel in WRITERS {
        let text = production(rel);
        checked += text.lines().count();
        for (n, line) in text.lines().enumerate() {
            if MAKES.iter().any(|m| line.contains(m)) {
                offenders.push(format!("src/{rel}:{}: {}", n + 1, line.trim()));
            }
        }
    }
    for rel in READERS {
        let text = production(rel);
        checked += text.lines().count();
        for (n, line) in text.lines().enumerate() {
            if line.contains(READS) {
                offenders.push(format!("src/{rel}:{}: {}", n + 1, line.trim()));
            }
        }
    }
    assert!(checked > 3000, "the scan read the modules: {checked} lines");
    assert!(
        offenders.is_empty(),
        "made or read past crate::fs::private:\n{}",
        offenders.join("\n")
    );
}
