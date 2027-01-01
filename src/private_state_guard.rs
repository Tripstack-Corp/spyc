//! Guard: every create in the crate, a socket bound or a link made among
//! them, goes through [`crate::state::private`], or is listed here with why
//! it may not. Private state is `0700` and `0600` whatever the umask; a file
//! written for the user in their own directory keeps the user's umask, and is
//! listed.
//!
//! It reads the production code of every file under `src` and the jar's
//! `crates/spyc-jar/src`
//! (`guard_support::production_half`, comments and strings blanked) for the
//! calls that make a file or directory: a plain `create_dir_all` back in a
//! state module fails it. An exception names its file and, for a file that
//! also writes private state, the line's text.

use std::path::Path;

use crate::guard_support::{code_only, production_half, test_module_files};
use crate::size_guard::{is_test_module, rust_sources};

/// The one helper every private-state create goes through.
const HELPER: &str = "src/state/private.rs";

/// The jar's crate, which can't reach [`HELPER`]: each create there is
/// listed, its store's by line.
const JAR_SRC: &str = "crates/spyc-jar/src/";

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
    "write_atomic_unsynced(",
    "write_atomic_with_permissions(",
    "write_durable(",
    "copy_atomic(",
    ".persist(",
    ".persist_noclobber(",
];

/// What makes a socket or a link, read as a call only where no name runs
/// into it (`symlink(` and not `is_symlink(`): a socket bound, or a link
/// made, in the state directory goes around the helper's checks as much as
/// a file does.
const BOUNDED_CREATES: &[&str] = &[
    "UnixListener::bind(",
    "net::bind(",
    "bindat(",
    "symlink(",
    "symlinkat(",
    "hard_link(",
    "linkat(",
    "mkdirat(",
    "renameat(",
];

/// What makes a file or directory, read where it is named without a call
/// too, a function passed as a value (`save_in(dir, m, crate::fs::write_atomic)`,
/// `try_for_each(std::fs::create_dir_all)`), as a whole name: no letter,
/// digit or `_` right before or after it.
const NAMED_CREATES: &[&str] = &[
    "create_dir_all",
    "create_dir",
    "File::create",
    "File::create_new",
    "fs::write",
    "fs::rename",
    "fs::copy",
    "write_atomic",
    "write_atomic_unsynced",
    "write_atomic_with_permissions",
    "write_durable",
    "copy_atomic",
];

fn ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Whether `line` names `name`, one of [`NAMED_CREATES`], as a whole name,
/// outside a `use`, which makes nothing.
fn names(line: &str, name: &str) -> bool {
    let item = line.trim_start();
    let item = item
        .strip_prefix("pub(crate) ")
        .or_else(|| item.strip_prefix("pub(super) "))
        .or_else(|| item.strip_prefix("pub "))
        .unwrap_or(item);
    if item.starts_with("use ") {
        return false;
    }
    line.match_indices(name).any(|(at, _)| {
        !line[..at].chars().next_back().is_some_and(ident)
            && !line[at + name.len()..].chars().next().is_some_and(ident)
    })
}

/// Whether `line` calls `call`, one of [`BOUNDED_CREATES`]: no letter,
/// digit or `_` right before it.
fn calls(line: &str, call: &str) -> bool {
    line.match_indices(call).any(|(at, _)| {
        !line[..at]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '_')
    })
}

/// What makes a temporary directory, or a path in the shared one. A whole
/// file's exception never excuses one, only an exception naming its line: a
/// temporary directory goes through `state::private::temp_dir`, `0700`
/// whatever the umask.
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
        "src/git/claim.rs",
        "tempfile::Builder::new()",
        "that lock file while it is written, beside its place, which it is moved to whole",
    ),
    (
        "src/git/claim.rs",
        "",
        "a git worktree's lock file, among its admin files in the user's repository, at the user's umask as git makes it",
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
        "src/fs/ops/apart.rs",
        "tempfile::Builder::new()",
        "a 0700 folder beside the file a copy replaces, where the new one is made whole; it has to be on that file's disk",
    ),
    (
        "src/fs/ops/apart.rs",
        "",
        "the mark in that folder, made 0600 and new",
    ),
    (
        "src/fs/ops/arrive.rs",
        "fs::rename(from, to)?;",
        "what was made in that folder, moved to its place among the user's files",
    ),
    (
        "src/fs/trash/freedesktop.rs",
        "",
        "the user's own system trash, which their desktop shares: its folders made 0700 and what says where an item was 0600, by the freedesktop rules",
    ),
    (
        "src/fs/ops/moved.rs",
        "",
        "the copy of a folder that the user moves to another disk, no more open than that one",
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
        "src/fs/saved.rs",
        "",
        "a pager's output or a pane's text the user saves, in their own directory at their umask",
    ),
    (
        "src/app/pager_handler/image.rs",
        "",
        "an image the user saves into their working directory, at their umask",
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
        "src/pane/launch_env.rs",
        "",
        "a tab's launch record, tempfile's 0600 file in a directory state::private::temp_dir made",
    ),
    (
        "src/fuzz.rs",
        "",
        "the fuzz facade's scratch files, in a directory state::private::temp_dir made",
    ),
    (
        "src/fs/atomic.rs",
        "",
        "the atomic write itself, for a file of the user's outside the state directory, each caller listed here (cwd_file, skill, wiring, and context with no state directory); its temporary file is tempfile's 0600; no private state reaches it (no_private_state_reaches_the_atomic_write): state::private::write is that",
    ),
    (
        "src/pane/ssh_agent.rs",
        "",
        "the per-tab SSH agent links, in the runtime directory the jars' place makes 0700 and checks with private_dir",
    ),
    (
        "src/mcp/far.rs",
        "UnixListener::bind(path)",
        "a remote tab's door, beside its forwards in the runtime directory, which private_dir has checked, and made 0600",
    ),
    (
        "src/pane/jar/place.rs",
        "",
        "the jars' socket directories in the runtime directory, and the one the forwards to other hosts' jars listen in, made 0700 and checked with private_dir, and a failed jar's record there",
    ),
    (
        "src/context.rs",
        "crate::fs::write_atomic_unsynced(path",
        "the context file with no state directory, SPYC_CONTEXT's direct mode, beside the launch directory's files: write_atomic_unsynced's 0600 file put in place whole",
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
        ".create_new(true)",
        "puts an inventory item in the user's chosen directory, then gives it its mode",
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
        "crates/spyc-jar/src/store.rs",
        "DirBuilder::new().mode(0o700).create(copies)",
        "a jar's own copies folder beside its socket, 0700, checked with private_dir before a copy goes in",
    ),
    (
        "crates/spyc-jar/src/store.rs",
        "rustix::fs::mkdirat(&held,",
        "a copy's entry, 0700, made through the handle of the folder held_dir opened without following a link and checked with trusted",
    ),
    (
        "crates/spyc-jar/src/store.rs",
        "OFlags::CREATE | OFlags::EXCL",
        "a copy's partial file, 0600, made through its new entry's handle",
    ),
    (
        "crates/spyc-jar/src/store.rs",
        "rustix::fs::renameat(&at, PARTIAL, &at, ENTRY_FILE)",
        "a copy renamed into place within its entry's handle",
    ),
    (
        "crates/spyc-jar/src/store.rs",
        "rustix::fs::renameat(&held, hidden.as_str(), &held, name.as_str())",
        "a copy's entry, made and locked under a hidden name, given its own within the handle held_dir opened",
    ),
    (
        "src/state/private/if_none.rs",
        "rustix::fs::renameat(dir, tmp, dir, name)",
        "the helper's own rename of the file it made, through the handle of its folder",
    ),
    (
        "crates/spyc-jar/src/handover.rs",
        "std::fs::write(PathBuf::from(dir).join(",
        "an ignored test run by hand writes the fuzz seed into the folder SPYC_JAR_SEED_DIR names",
    ),
    (
        "crates/spyc-jar/src/proto.rs",
        "std::fs::write(",
        "an ignored test run by hand writes the fuzz seed into the folder SPYC_JAR_SEED_DIR names",
    ),
    (
        "crates/spyc-jar/src/jar/mod.rs",
        "",
        "the jar's socket folder in the runtime directory, 0700 and checked with private_dir, and its socket bound there again when a cleaner removed it",
    ),
    (
        "crates/spyc-jar/src/cli.rs",
        "",
        "the jar's socket folder at its start, 0700 and checked (socket_dir), and its socket, made 0600",
    ),
    (
        "crates/spyc-jar/src/lock.rs",
        "",
        "the jar's lock file beside its socket, 0600, made again under a name of its own and linked into place",
    ),
    (
        "crates/spyc-jar/src/record.rs",
        "",
        "the jar's record beside its socket, 0600, and its newer half put in its place",
    ),
    (
        "crates/spyc-jar/src/attach.rs",
        "",
        "a debug build's test handshake files at the path SPYC_ATTACH_HOLD_INPUT names; a release build makes none",
    ),
    (
        "crates/spyc-jar/src/dead_socket.rs",
        "",
        "test-only (cfg(any(test, feature = \"test-support\"))): a socket that refuses, in the test's own directory",
    ),
    (
        "crates/spyc-jar/src/patience/sampler.rs",
        "",
        "a hung test's process samples on a macOS CI runner, in $RUNNER_TEMP/hang-samples, which CI uploads",
    ),
    (
        "src/mcp/server.rs",
        "UnixListener::bind(crate::state::private::held_path(&sock))",
        "the MCP socket, bound at umask 077 in the state directory state::private::make_dir walked to and checked, by a path through the root's held handle on Linux (state::private::held_path); a socket is bound only by a path, and a client's connect checks its directory, the socket's owner and the listener's uid",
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
        .filter(|(_, line)| {
            CREATES.iter().any(|c| line.contains(c))
                || BOUNDED_CREATES.iter().any(|c| calls(line, c))
                || NAMED_CREATES.iter().any(|c| names(line, c))
        })
        .map(|(n, line)| (n + 1, line.trim().to_string()))
        .collect()
}

#[test]
fn every_create_goes_through_the_state_helper_or_is_listed() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    let sources: Vec<(String, String)> = rust_sources(repo)
        .into_iter()
        .filter(|(path, _)| path.starts_with("src/") || path.starts_with(JAR_SRC))
        .collect();
    let tests = test_module_files(&sources, |p| is_test_module(p) || p.ends_with("_guard.rs"));
    let mut used = vec![false; EXCEPTIONS.len()];
    let (mut scanned, mut seen) = (0, 0);
    let (mut jar_scanned, mut jar_seen) = (0, 0);
    let mut found = Vec::new();
    for (path, src) in &sources {
        if is_test_module(path) || tests.contains(path) || path == HELPER {
            continue;
        }
        scanned += 1;
        let in_jar = path.starts_with(JAR_SRC);
        jar_scanned += usize::from(in_jar);
        for (n, line) in creates_in(src) {
            seen += 1;
            jar_seen += usize::from(in_jar);
            match excused_by(path, &line) {
                Some(i) => used[i] = true,
                None => found.push(format!("{path}:{n}: {line}")),
            }
        }
    }
    assert!(
        scanned > 100 && seen > 20,
        "premise: {scanned} files, {seen} creates read"
    );
    assert!(
        jar_scanned > 10 && jar_seen > 10,
        "premise: {jar_scanned} of the jar's files, {jar_seen} creates read"
    );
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
    assert!(
        stale.is_empty(),
        "an exception that matches no create: remove it\n{}",
        stale.join("\n")
    );
}

/// A temporary directory made in a file with a whole-file exception is still
/// found: only an exception naming its line excuses it.
#[test]
fn a_temporary_directory_is_found_in_a_file_listed_whole() {
    let copy = "std::fs::copy(&from, &to)?;";
    assert!(
        excused_by("src/fs/ops.rs", copy).is_some(),
        "premise: src/fs/ops.rs is listed whole"
    );
    for line in [
        "let scratch = tempfile::tempdir()?;",
        "let dir = std::env::temp_dir();",
    ] {
        assert_eq!(
            creates_in(line).len(),
            1,
            "premise: the scan reads {line:?} as a create"
        );
        assert_eq!(
            excused_by("src/fs/ops.rs", line),
            None,
            "{line:?} was excused by a whole-file exception"
        );
    }
}

/// A socket bound and a link made are read as creates, and a name that only
/// holds one of their calls (`is_symlink(`) isn't.
#[test]
fn the_scan_reads_a_bind_and_a_link_as_creates() {
    for line in [
        "let l = UnixListener::bind(&sock)?;",
        "rustix::net::bind(&fd, &addr)?;",
        "std::os::unix::fs::symlink(&to, &at)?;",
        "symlink(&to, &at)?;",
        "std::fs::hard_link(&from, &to)?;",
        "rustix::fs::symlinkat(&to, &dir, name)?;",
        "rustix::fs::linkat(&dir, a, &dir, b, flags)?;",
        "rustix::fs::mkdirat(&held, name, Mode::RWXU)?;",
        "rustix::fs::renameat(&at, from, &at, to)?;",
    ] {
        assert_eq!(
            creates_in(line).len(),
            1,
            "{line:?} wasn't read as a create"
        );
    }
    for line in [
        "if meta.file_type().is_symlink() {",
        "out.add_symlink(name, target, opts)?;",
        "rustix::fs::unlinkat(&dir, name, flags)?;",
        "fn bind(tx: &Sender, meta: &Value) {",
    ] {
        assert_eq!(creates_in(line).len(), 0, "{line:?} was read as a create");
    }
}

/// A create named without a call, a function passed as a value, is read as
/// one, and a name that only holds one of theirs isn't.
#[test]
fn the_scan_reads_a_create_named_without_a_call() {
    for line in [
        "save_in(&dir, manifest, crate::fs::write_atomic)?;",
        "save_in(&dir, manifest, crate::fs::write_durable)?;",
        "[dir].into_iter().try_for_each(std::fs::create_dir_all)?;",
        "let made: Vec<_> = paths.iter().map(std::fs::File::create).collect();",
        "let put = std::fs::write;",
    ] {
        assert_eq!(
            creates_in(line).len(),
            1,
            "{line:?} wasn't read as a create"
        );
    }
    for line in [
        "let write_atomically = true;",
        "fn create_directory_listing() {}",
        "if allow_create_dir_all_later {",
        "let f = std::fs::File::open(p)?;",
    ] {
        assert_eq!(creates_in(line).len(), 0, "{line:?} was read as a create");
    }
}

/// No module that keeps private state writes through `crate::fs`'s atomic
/// write, so its exception's reason holds: what is in the state directory
/// goes through `state::private`.
#[test]
fn no_private_state_reaches_the_atomic_write() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    let sources = rust_sources(repo);
    let state_modules = |path: &str| {
        path.starts_with("src/state/")
            || path.starts_with("src/pane/jar/")
            || matches!(
                path,
                "src/proc_group/boot.rs" | "src/stderr_capture.rs" | "src/mcp/server.rs"
            )
    };
    let mut scanned = 0;
    let mut found = Vec::new();
    for (path, src) in sources
        .iter()
        .filter(|(p, _)| state_modules(p) && !is_test_module(p))
    {
        scanned += 1;
        for (n, line) in code_only(&production_half(src)).lines().enumerate() {
            if [
                "write_atomic",
                "write_atomic_unsynced",
                "write_atomic_with_permissions",
                "write_durable",
                "copy_atomic",
            ]
            .iter()
            .any(|w| names(line, w))
            {
                found.push(format!("{path}:{}: {}", n + 1, line.trim()));
            }
        }
    }
    assert!(scanned > 20, "premise: {scanned} state modules read");
    assert!(
        found.is_empty(),
        "private state written through crate::fs's atomic write, not state::private:\n{}",
        found.join("\n")
    );
}

/// The scan reads a plain create in production code as one, and none in a
/// test module, a comment or a string.
#[test]
fn the_scan_reads_a_plain_create_and_nothing_else() {
    let src = "fn save(d: &Path) {\n    std::fs::create_dir_all(d).ok();\n    // std::fs::create_dir_all(d)\n    let s = \"fs::write(\";\n}\n#[cfg(test)]\nmod tests {\n    fn t() { std::fs::write(p, b).unwrap(); }\n}\n";
    assert_eq!(
        creates_in(src),
        [(2, "std::fs::create_dir_all(d).ok();".to_string())]
    );
}
