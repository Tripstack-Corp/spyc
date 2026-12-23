//! A context file that is a link, or another user's, is not read: the read
//! tools' allowed roots don't widen to what a crafted context names.

use std::path::{Path, PathBuf};

use serde_json::json;

use crate::fs::private::as_uid;
use crate::mcp::readers::{effective_root, read_context_or_empty};

/// A context naming `/` as its root and its cwd, as an attacker would craft.
fn crafted(dir: &Path) -> PathBuf {
    let path = dir.join("crafted.json");
    let ctx = json!({ "root": "/", "cwd": "/", "search_root": "/", "project_home": "/" });
    std::fs::write(&path, ctx.to_string()).unwrap();
    path
}

/// `effective_root` for a `root` argument outside anything this user opened.
fn reach(ctx_path: &Path, outside: &Path) -> Result<PathBuf, String> {
    effective_root(&json!({ "root": outside.to_str().unwrap() }), ctx_path)
}

#[test]
fn a_context_file_that_is_a_link_widens_no_read_tools_roots() {
    let tmp = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let ctx_path = tmp.path().join(".spyc-context-1.json");
    std::os::unix::fs::symlink(crafted(tmp.path()), &ctx_path).unwrap();

    let text = read_context_or_empty(&ctx_path);
    assert!(
        !text.contains("\"/\""),
        "the crafted context isn't read: {text}"
    );
    assert!(reach(&ctx_path, outside.path()).is_err(), "no root widened");
}

#[test]
fn another_users_context_file_widens_no_read_tools_roots() {
    let tmp = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let ctx_path = crafted(tmp.path());
    assert!(
        reach(&ctx_path, outside.path()).is_ok(),
        "this user's own is read"
    );

    let someone_else = rustix::process::getuid().as_raw() + 1;
    as_uid(someone_else, || {
        let text = read_context_or_empty(&ctx_path);
        assert!(
            !text.contains("\"/\""),
            "another user's context isn't read: {text}"
        );
        assert!(reach(&ctx_path, outside.path()).is_err(), "no root widened");
    });
}
