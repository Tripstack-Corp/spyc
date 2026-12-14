//! Guard: every create in the crate goes through [`crate::state::private`],
//! or is listed here with why it may not (the owner's ruling of 2026-12-14,
//! condition 4). Private state is `0700` and `0600` whatever the umask; a
//! file written for the user in their own directory keeps the user's umask,
//! and is listed.
//!
//! It reads the production code of every file under `src`
//! (`guard_support::production_half`, comments and strings blanked) for the
//! calls that make a file or directory: a plain `create_dir_all` back in a
//! state module fails it. An exception names its file and, for a file that
//! also writes private state, the line's text.

use std::path::Path;

use crate::guard_support::{code_only, production_half, test_module_files};
use crate::size_guard::{is_test_module, rust_sources};

/// The one helper every private-state create goes through.
const HELPER: &str = "src/state/private.rs";

/// What makes a file or directory.
const CREATES: &[&str] = &[
    "create_dir_all(",
    "create_dir(",
    "DirBuilder::new(",
    "File::create(",
    "File::create_new(",
    "fs::write(",
    "fs::rename(",
    "fs::copy(",
    ".create(true)",
    ".create_new(true)",
    "OFlags::CREATE",
    "tempfile::tempdir(",
    "tempfile::tempfile(",
    "tempfile::Builder::new(",
    "TempDir::new(",
    "tempdir_in(",
    "env::temp_dir()",
    "NamedTempFile::new",
    "write_atomic(",
    "write_atomic_with_permissions(",
    "write_durable(",
    "copy_atomic(",
    ".persist(",
    ".persist_noclobber(",
];

/// What makes a temporary directory, or a path in the shared one. A whole
/// file's exception never excuses one, only an exception naming its line
/// (the owner's ruling of 2026-12-14, R6): a temporary directory goes
/// through `state::private::temp_dir`, `0700` whatever the umask.
const TEMP_CREATES: &[&str] = &[
    "tempfile::tempdir(",
    "tempfile::Builder::new(",
    "TempDir::new(",
    "tempdir_in(",
    "env::temp_dir()",
];

/// Each create that doesn't go through [`HELPER`]: its file, a text its line
/// holds (empty for every line of a file that writes no private state), and
/// why.
const EXCEPTIONS: &[(&str, &str, &str)] = &[
    (
        "src/git/worktree.rs",
        "",
        "a git worktree's files and its admin files, in the user's repository at the user's umask, as git makes them",
    ),
    (
        "src/git/restore.rs",
        "",
        "a file restored from git into the user's worktree, at the user's umask",
    ),
    (
        "src/app/prompt.rs",
        "",
        "a file or directory the user names at a prompt, made where they asked at their umask",
    ),
    (
        "src/merge_driver.rs",
        "",
        "git's merge driver: the merged file and the user's git config, in the user's repository",
    ),
    (
        "src/fs/ops.rs",
        "",
        "the file commander's copy and move of the user's files, at the user's umask",
    ),
    (
        "src/archive/read/mod.rs",
        "",
        "an archive's members, extracted into a staging directory state::private::make_dir made 0700, or where the user asked, at their umask",
    ),
    (
        "src/archive/write.rs",
        "",
        "an archive the user writes, beside its source, at the user's umask",
    ),
    (
        "src/config/project_file.rs",
        "",
        "a per-project config file in the user's config directory, theirs to edit, at their umask",
    ),
    (
        "src/skill/mod.rs",
        "",
        "the agent skill's files in the agent's own skills directory, at the user's umask",
    ),
    (
        "src/wiring/file.rs",
        "",
        "an agent's own configuration (its MCP entry and hooks), which keeps the file's own mode",
    ),
    (
        "src/ui/pager/construct.rs",
        "",
        "a pager buffer the user saves, in their own directory at their umask",
    ),
    (
        "src/pane/scroll.rs",
        "",
        "a pane's text the user saves, in their own directory at their umask",
    ),
    (
        "src/app/effect/executor.rs",
        "",
        "a pager's output the user saves, into their working directory at their umask",
    ),
    (
        "src/app/pager_handler/image.rs",
        "",
        "an image the user saves into their working directory, and one for the viewer in image_ops' private 0700 scratch directory",
    ),
    (
        "src/app/mermaid_ops.rs",
        "",
        "a rendered diagram for the viewer, in image_ops' private 0700 scratch directory",
    ),
    (
        "src/app/image_ops.rs",
        "",
        "the viewer's scratch directory, which tempfile makes 0700",
    ),
    (
        "src/app/tasks.rs",
        "std::fs::create_dir(&dir).unwrap()",
        "a test module's directory: menu_action_tests is cfg(test) and pub(super), which production_half keeps",
    ),
    (
        "src/app/tasks.rs",
        "tempfile::tempdir().unwrap()",
        "a test module's directory: menu_action_tests is cfg(test) and pub(super), which production_half keeps",
    ),
    (
        "src/app/cwd_file.rs",
        "",
        "the directory spyc ends in, written to the file the user's shell named (--cwd-file)",
    ),
    (
        "src/app/worktree_clean.rs",
        "",
        "a removed worktree's changed files, staged under the temporary directory until the graveyard archives them",
    ),
    (
        "src/child_io.rs",
        "",
        "a child's output in a nameless temporary file, which tempfile makes 0600",
    ),
    (
        "src/pane/launch_env.rs",
        "",
        "a tab's launch record in a 0700 directory tempfile makes, its file 0600",
    ),
    (
        "src/fuzz.rs",
        "",
        "the fuzz facade's scratch files in a tempfile directory",
    ),
    (
        "src/fs/atomic.rs",
        "",
        "the atomic write itself: its temporary file is tempfile's 0600; private state reaches it through state::private::write",
    ),
    (
        "src/pane/ssh_agent.rs",
        "",
        "the per-tab SSH agent links, in the runtime directory the jars' place makes 0700 and checks with private_dir",
    ),
    (
        "src/pane/jar/place.rs",
        "",
        "the jars' socket directories in the runtime directory, made 0700 and checked with private_dir, and a failed jar's record there",
    ),
    (
        "src/pane/jar/tokens.rs",
        "",
        "jar-tokens: made 0700 and checked with private_dir, one found open repaired by tokens::repair, which also removes what isn't this user's; each token 0600",
    ),
    (
        "src/pane/jar/start_mark.rs",
        "",
        "a jar's start mark, 0600 beside its token in jar-tokens, which is made 0700 and checked with private_dir",
    ),
    (
        "src/context.rs",
        "std::fs::write(&tmp",
        "the context file with no state directory, SPYC_CONTEXT's direct mode, beside the launch directory's files",
    ),
    (
        "src/context.rs",
        "std::fs::rename(&tmp, path)",
        "the context file with no state directory, SPYC_CONTEXT's direct mode, beside the launch directory's files",
    ),
    (
        "src/state/mod.rs",
        "std::fs::create_dir_all(&dir).ok()?",
        "the cfg(not(unix)) fallback, never built: spyc runs on Unix only",
    ),
    (
        "src/state/mod.rs",
        ".create(true)",
        "the cfg(not(unix)) fallback, never built: spyc runs on Unix only",
    ),
    (
        "src/state/mod.rs",
        ".create_new(true)",
        "the cfg(not(unix)) fallback, never built: spyc runs on Unix only",
    ),
    (
        "src/state/graveyard.rs",
        "create_dir_all(dest_dir)",
        "restores a deleted file where the user asked, at their umask",
    ),
    (
        "src/state/inventory.rs",
        "std::fs::copy(&src, &dst)",
        "puts an inventory item in the user's chosen directory, at their umask",
    ),
    (
        "src/pane/jar/store.rs",
        "std::fs::rename(&incoming, &file)",
        "puts a checked spyc-jar in place inside jar-bin, which state::private::make_dir made",
    ),
    (
        "src/app/archive/writes.rs",
        "std::fs::rename(from, to)",
        "moves a staged member inside an archive's staging directory, which state::private::make_dir made",
    ),
    (
        "src/app/archive.rs",
        "std::fs::rename(&root, &aside)",
        "moves an archive's staging directory aside, inside the state directory, to remove it",
    ),
    (
        "src/proc_group/boot.rs",
        "tempfile::tempdir()",
        "a unit test's boot record with no state directory pinned, in the test's own temporary directory",
    ),
    (
        "src/fork_lock.rs",
        "",
        "test-only functions (cfg(test)): a test writes its programs under the fork lock",
    ),
    (
        "src/proc_group/boot.rs",
        "NamedTempFile::new_in(dir)",
        "the boot's start, drafted as tempfile's 0600 file in a directory state::private::make_dir made",
    ),
    (
        "src/proc_group/boot.rs",
        ".persist_noclobber(",
        "the boot's start, kept without replacing another spyc's, inside a directory state::private::make_dir made",
    ),
];

/// The exception that excuses `line` of the file `path`, by its place in
/// [`EXCEPTIONS`]: one naming the line's text, or the file's whole one for a
/// create that makes no temporary directory.
fn excused_by(path: &str, line: &str) -> Option<usize> {
    EXCEPTIONS.iter().position(|(file, text, _)| {
        *file == path
            && line.contains(text)
            && !(text.is_empty() && TEMP_CREATES.iter().any(|t| line.contains(t)))
    })
}

/// The creates in `src`, the production code of `path`, by line and text.
fn creates_in(src: &str) -> Vec<(usize, String)> {
    code_only(&production_half(src))
        .lines()
        .enumerate()
        .filter(|(_, line)| CREATES.iter().any(|c| line.contains(c)))
        .map(|(n, line)| (n + 1, line.trim().to_string()))
        .collect()
}

#[test]
fn every_create_goes_through_the_state_helper_or_is_listed() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    let sources: Vec<(String, String)> = rust_sources(repo)
        .into_iter()
        .filter(|(path, _)| path.starts_with("src/"))
        .collect();
    let tests = test_module_files(&sources, |p| is_test_module(p) || p.ends_with("_guard.rs"));
    let mut used = vec![false; EXCEPTIONS.len()];
    let (mut scanned, mut seen) = (0, 0);
    let mut found = Vec::new();
    for (path, src) in &sources {
        if is_test_module(path) || tests.contains(path) || path == HELPER {
            continue;
        }
        scanned += 1;
        for (n, line) in creates_in(src) {
            seen += 1;
            match excused_by(path, &line) {
                Some(i) => used[i] = true,
                None => found.push(format!("{path}:{n}: {line}")),
            }
        }
    }
    assert!(scanned > 100 && seen > 20, "premise: {scanned} files, {seen} creates read");
    assert!(
        found.is_empty(),
        "a create outside crate::state::private: private state goes through it, and a file \
         written for the user in their own directory is listed in EXCEPTIONS with why:\n{}",
        found.join("\n")
    );
    let stale: Vec<String> = EXCEPTIONS
        .iter()
        .zip(&used)
        .filter(|(_, used)| !**used)
        .map(|((file, text, _), _)| format!("{file}: {text:?}"))
        .collect();
    assert!(stale.is_empty(), "an exception that matches no create: remove it\n{}", stale.join("\n"));
}

/// A temporary directory made in a file with a whole-file exception is still
/// found: only an exception naming its line excuses it.
#[test]
fn a_temporary_directory_is_found_in_a_file_listed_whole() {
    let copy = "std::fs::copy(&from, &to)?;";
    assert!(excused_by("src/fs/ops.rs", copy).is_some(), "premise: src/fs/ops.rs is listed whole");
    for line in ["let scratch = tempfile::tempdir()?;", "let dir = std::env::temp_dir();"] {
        assert_eq!(creates_in(line).len(), 1, "premise: the scan reads {line:?} as a create");
        assert_eq!(excused_by("src/fs/ops.rs", line), None, "{line:?} was excused by a whole-file exception");
    }
}

/// The scan reads a plain create in production code as one, and none in a
/// test module, a comment or a string.
#[test]
fn the_scan_reads_a_plain_create_and_nothing_else() {
    let src = "fn save(d: &Path) {\n    std::fs::create_dir_all(d).ok();\n    // std::fs::create_dir_all(d)\n    let s = \"fs::write(\";\n}\n#[cfg(test)]\nmod tests {\n    fn t() { std::fs::write(p, b).unwrap(); }\n}\n";
    assert_eq!(creates_in(src), [(2, "std::fs::create_dir_all(d).ok();".to_string())]);
}
