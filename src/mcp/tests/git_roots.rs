//! The git tools with a `root` below a worktree's top: they answer for the
//! worktree it is in. One in no repository says so, where an empty list would
//! read as a clean tree.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::super::protocol::{dispatch, read_at_root};
use super::parse_response;
use crate::context;
use crate::git::test_support::branch_repo;

/// A context file for the project at `root`.
pub(super) fn context_at(root: &Path) -> PathBuf {
    let ctx = context::SpycContext {
        root: root.to_path_buf(),
        cwd: root.to_path_buf(),
        cursor_file: None,
        picks: vec![],
        inventory: vec![],
        filter: None,
        git_branch: None,
        project_home: Some(root.to_path_buf()),
        search_root: Some(root.to_path_buf()),
        on_another_host: None,
        session_name: String::new(),
        pid: 0,
        version: String::new(),
        archive_mounts: Vec::new(),
    };
    let ctx_path = context::context_path(root);
    context::write_context_file(&ctx_path, &ctx).unwrap();
    ctx_path
}

/// `tool`'s reply for `root`: its text, a JSON list's items sorted as a status
/// comes in no fixed order, and whether it is an error.
fn asked(ctx_path: &Path, tool: &str, root: &Path) -> (String, bool) {
    let mut output = Vec::new();
    let args: Value = json!({"root": root.display().to_string()});
    dispatch(
        &mut output,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": tool, "arguments": args}})
        .to_string(),
        ctx_path,
        None,
    )
    .unwrap();
    let resp = parse_response(&output);
    let text = resp["result"]["content"][0]["text"].as_str();
    let text = text.unwrap_or_else(|| panic!("a text reply: {resp}"));
    let text = serde_json::from_str::<Vec<Value>>(text).map_or_else(
        |_| text.to_string(),
        |mut items| {
            items.sort_by_key(Value::to_string);
            Value::Array(items).to_string()
        },
    );
    (text, resp["result"]["isError"] == json!(true))
}

const TOOLS: [&str; 3] = ["git_status", "git_log", "git_diff"];

#[test]
fn a_root_below_the_top_answers_for_its_worktree() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let repo = branch_repo(&root);
        std::fs::write(repo.join("other/keep.txt"), "changed\n").unwrap();
        let ctx_path = context_at(&root);
        for tool in TOOLS {
            let top = asked(&ctx_path, tool, &repo);
            assert!(!top.1 && top.0.len() > 2, "premise: {tool}: {top:?}");
            assert_eq!(asked(&ctx_path, tool, &repo.join("proj")), top, "{tool}");
        }
    });
}

#[test]
fn a_root_in_no_repository_is_said_to_be_in_none() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let ctx_path = context_at(&root);
        for tool in TOOLS {
            let (said, error) = asked(&ctx_path, tool, &root);
            assert!(error, "{tool}: {said}");
            assert_eq!(
                said,
                format!("{tool}: {} is in no git repository", root.display())
            );
        }
    });
}

/// A repository on a disk that doesn't answer: its config is a FIFO nothing
/// writes to, so opening it waits for good. Finding the root opens it, and the
/// call still ends at its limit.
#[test]
fn a_repository_that_doesnt_answer_ends_the_call_at_its_limit() {
    use std::os::unix::fs::OpenOptionsExt as _;
    use std::time::Duration;

    use crate::fork_lock::Fork as _;

    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let repo = branch_repo(&root);
        let ctx_path = context_at(&repo);
        let git = repo.join(".git");
        std::fs::rename(git.join("config"), git.join("config-kept")).unwrap();
        let made = std::process::Command::new("mkfifo")
            .arg(git.join("config"))
            .fork_status()
            .unwrap();
        assert!(made.success(), "premise: mkfifo");

        let args = json!({"root": repo.display().to_string()});
        let call = std::thread::spawn(move || {
            let limit = Duration::from_millis(100);
            read_at_root(limit, "git_status", &args, &ctx_path, |_| Ok(()))
        });
        crate::patience::until("the call's end", Duration::from_millis(10), || {
            call.is_finished()
        });
        let found = call.join().unwrap();

        // The config back, then the FIFO's reader let go: with none there, the
        // open fails and there is no one to let go.
        std::fs::rename(git.join("config"), git.join("fifo")).unwrap();
        std::fs::rename(git.join("config-kept"), git.join("config")).unwrap();
        let nonblocking = i32::try_from(rustix::fs::OFlags::NONBLOCK.bits()).unwrap();
        let writer = std::fs::File::options()
            .write(true)
            .custom_flags(nonblocking)
            .open(git.join("fifo"));
        drop(writer);
        assert_eq!(found, Err("git_status timed out: timed out".to_string()));
    });
}

/// A root on a disk that doesn't answer keeps a thread for each of the first few
/// calls only: the next is told so at once, another root is read all the same,
/// and that one is read again once the disk answers (#2790).
#[test]
fn a_root_that_doesnt_answer_keeps_only_a_few_threads() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, mpsc};
    use std::time::Duration;

    let tmp = tempfile::tempdir().unwrap();
    let tmp = std::fs::canonicalize(tmp.path()).unwrap();
    let (dead, well) = (tmp.join("dead"), tmp.join("well"));
    std::fs::create_dir(&dead).unwrap();
    std::fs::create_dir(&well).unwrap();
    let ctx_path = tmp.join("ctx.json");
    std::fs::write(&ctx_path, json!({"root": tmp, "cwd": tmp}).to_string()).unwrap();

    let begun = Arc::new(AtomicUsize::new(0));
    let (answers, disk) = mpsc::channel::<()>();
    let disk = Arc::new(Mutex::new(disk));
    let mut last = Ok(());
    for _ in 0..12 {
        let (begun, disk) = (begun.clone(), disk.clone());
        let args = json!({"root": dead});
        last = read_at_root(
            Duration::from_millis(50),
            "git_status",
            &args,
            &ctx_path,
            move |_| {
                begun.fetch_add(1, Ordering::SeqCst);
                let _ = disk.lock().unwrap().recv();
                Ok(())
            },
        );
    }
    let long = Duration::from_secs(60);
    let read = |root: &Path| {
        let args = json!({"root": root});
        read_at_root(long, "git_status", &args, &ctx_path, |_| Ok(()))
    };
    let other = read(&well);
    let kept = begun.load(Ordering::SeqCst);
    drop(answers);
    crate::patience::until("the root read again", Duration::from_millis(10), || {
        read(&dead).is_ok()
    });
    assert_eq!(other, Ok(()), "another root");
    assert!(kept <= 4, "{kept} threads kept for one root");
    let said = last.unwrap_err();
    assert!(said.contains("still wait"), "{said}");
}

/// `get_file_content` finds its root within its limit too: a `root` in a
/// repository that doesn't answer ends the call there (#2790).
#[test]
fn a_file_read_in_a_repository_that_doesnt_answer_ends_at_its_limit() {
    use std::os::unix::fs::OpenOptionsExt as _;
    use std::time::Duration;

    use crate::fork_lock::Fork as _;

    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let repo = branch_repo(&root);
        std::fs::write(repo.join("f.txt"), "text\n").unwrap();
        let ctx_path = context_at(&repo);
        let git = repo.join(".git");
        std::fs::rename(git.join("config"), git.join("config-kept")).unwrap();
        let made = std::process::Command::new("mkfifo")
            .arg(git.join("config"))
            .fork_status()
            .unwrap();
        assert!(made.success(), "premise: mkfifo");

        let args = json!({"root": repo.display().to_string(), "path": "f.txt"});
        let call = std::thread::spawn(move || {
            super::super::protocol::file_content(Duration::from_millis(100), &args, &ctx_path)
        });
        crate::patience::until("the call's end", Duration::from_millis(10), || {
            call.is_finished()
        });
        let found = call.join().unwrap();

        std::fs::rename(git.join("config"), git.join("fifo")).unwrap();
        std::fs::rename(git.join("config-kept"), git.join("config")).unwrap();
        let nonblocking = i32::try_from(rustix::fs::OFlags::NONBLOCK.bits()).unwrap();
        let writer = std::fs::File::options()
            .write(true)
            .custom_flags(nonblocking)
            .open(git.join("fifo"));
        drop(writer);
        assert_eq!(
            found,
            Err("get_file_content timed out: timed out".to_string())
        );
    });
}
