//! #2790: the git reads with a `root` below a repository's top, and `paths`
//! that lead out of it or name nothing. An empty answer reads as no change, so
//! a call that can't be answered says why instead.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::super::protocol::dispatch;
use super::git_diff_base::context_beside;
use super::parse_response;
use crate::git::test_support::run_git;

/// `tool` called with `args`: the reply's text, or its error's.
pub(super) fn call(ctx_path: &Path, tool: &str, args: &Value) -> Result<String, String> {
    let mut output = Vec::new();
    let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                      "params": {"name": tool, "arguments": args}});
    dispatch(&mut output, &call.to_string(), ctx_path, None).unwrap();
    let resp = parse_response(&output);
    let text = resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("a text reply: {resp}"))
        .to_string();
    if resp["result"]["isError"] == json!(true) {
        Err(text)
    } else {
        Ok(text)
    }
}

/// The four scopes of `git_diff`.
fn scopes() -> [Value; 4] {
    [
        json!({}),
        json!({"cached": true}),
        json!({"unstaged": true}),
        json!({"base": "main"}),
    ]
}

/// The fixture's files a diff's headers name.
fn files_in(diff: &str) -> Vec<&'static str> {
    ["sub/deep/c.txt", "sub/in.txt", "top.txt"]
        .into_iter()
        .filter(|name| diff.contains(&format!("diff --git a/{name} b/{name}")))
        .collect()
}

/// A repository on a branch off `main`, each of its three files changed in
/// every scope, and the context of a user browsing another folder.
fn changed_repo(tmp: &Path) -> (PathBuf, PathBuf) {
    let tmp = std::fs::canonicalize(tmp).unwrap();
    let repo = tmp.join("repo");
    std::fs::create_dir_all(repo.join("sub/deep")).unwrap();
    run_git(&repo, &["init", "-q", "--initial-branch=main"]);
    let write = |text: &str| {
        for name in ["top.txt", "sub/in.txt", "sub/deep/c.txt"] {
            std::fs::write(repo.join(name), text).unwrap();
        }
    };
    write("one\n");
    run_git(&repo, &["add", "."]);
    run_git(&repo, &["commit", "-q", "-m", "first"]);
    run_git(&repo, &["checkout", "-q", "-b", "feature"]);
    write("two\n");
    run_git(&repo, &["add", "."]);
    write("three\n");
    let ctx_path = context_beside(&tmp);
    (repo, ctx_path)
}

/// `args` with `more`'s fields.
fn with(args: &Value, more: &Value) -> Value {
    let mut args = args.clone();
    for (name, value) in more.as_object().unwrap() {
        args[name] = value.clone();
    }
    args
}

/// From a folder below the top, `git_status`, `git_log` and `git_diff` answer
/// for the whole repository, as they do from its top.
#[test]
fn a_root_below_the_top_is_that_repository() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, ctx) = changed_repo(tmp.path());
    std::os::unix::fs::symlink(repo.join("sub"), repo.join("link")).unwrap();
    // A status lists its files in no fixed order.
    let answer = |tool, args: &Value| {
        call(&ctx, tool, args).map(|text| {
            serde_json::from_str::<Vec<Value>>(&text).map_or(text, |mut rows| {
                rows.sort_by_key(|row| (tool == "git_status").then(|| row["path"].to_string()));
                json!(rows).to_string()
            })
        })
    };
    let mut faults = Vec::new();
    let mut calls: Vec<(&str, Value)> = scopes().map(|scope| ("git_diff", scope)).to_vec();
    calls.extend([("git_status", json!({})), ("git_log", json!({}))]);
    for (tool, args) in calls {
        let at_top = answer(tool, &with(&args, &json!({"root": repo})));
        assert!(
            at_top.as_ref().is_ok_and(|text| text.len() > 2),
            "premise: {tool} {args}: {at_top:?}"
        );
        for below in ["sub", "sub/deep", "link"] {
            let said = answer(tool, &with(&args, &json!({"root": repo.join(below)})));
            if said != at_top {
                faults.push(format!("{tool} {args} from {below}: {said:?}"));
            }
        }
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

/// `paths` go by the `root` given: `.` is that folder, `..` the one above it,
/// and an absolute path is itself, by whatever name leads to it.
#[test]
fn paths_go_by_the_root_given() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, ctx) = changed_repo(tmp.path());
    let alias = repo.with_file_name("alias");
    std::os::unix::fs::symlink(&repo, &alias).unwrap();
    let all = &["sub/deep/c.txt", "sub/in.txt", "top.txt"][..];
    let sub = &all[..2];
    let absolute = |name: &str| repo.join(name).display().to_string();
    let cases: [(&str, Value, &[&str]); 12] = [
        ("", json!(["."]), all),
        ("", json!(["sub/deep/.."]), sub),
        ("", json!(["../repo/top.txt"]), &["top.txt"]),
        ("", json!([absolute("sub")]), sub),
        ("", json!([absolute("")]), all),
        ("", json!([alias.join("sub/in.txt")]), &["sub/in.txt"]),
        ("", json!("top.txt"), &["top.txt"]),
        ("sub", json!(["."]), sub),
        ("sub", json!(["in.txt"]), &["sub/in.txt"]),
        ("sub", json!([".."]), all),
        (
            "sub",
            json!(["../top.txt", "deep/"]),
            &["sub/deep/c.txt", "top.txt"],
        ),
        ("sub", json!([absolute("top.txt")]), &["top.txt"]),
    ];
    let mut faults = Vec::new();
    for scope in scopes() {
        for (root, paths, wanted) in &cases {
            let args = json!({"root": repo.join(root), "paths": paths});
            let said = call(&ctx, "git_diff", &with(&scope, &args));
            if said.as_deref().map(files_in) != Ok(wanted.to_vec()) {
                faults.push(format!("{scope} {paths} from {root:?}: {said:?}"));
            }
        }
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

/// A path that leads out of the repository, or that names nothing in it, is
/// refused by name in every scope. One that is there and unchanged isn't, nor
/// is one that only the diff itself still has.
#[test]
fn a_path_that_cant_be_answered_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, ctx) = changed_repo(tmp.path());
    let mut faults = Vec::new();
    for scope in scopes() {
        for (root, path) in [
            ("", ".."),
            ("", "../sub"),
            ("", "/"),
            ("", "/etc/hosts"),
            ("", "*.txt"),
            ("", "no/such.txt"),
            ("", ""),
            ("sub", "../.."),
            // As the headers of a diff write it, which is by the top.
            ("sub", "sub/in.txt"),
        ] {
            // Beside one that is answered: part of an answer misleads too.
            let args = json!({"root": repo.join(root), "paths": [".", path]});
            match call(&ctx, "git_diff", &with(&scope, &args)) {
                Err(why) if why.contains("`paths`") && why.contains(&format!("`{path}`")) => {}
                said => faults.push(format!("{scope} {path:?} from {root:?}: {said:?}")),
            }
        }
        for wrong in [json!([1]), json!({"a": 1})] {
            let args = json!({"root": repo, "paths": wrong});
            if let Ok(said) = call(&ctx, "git_diff", &with(&scope, &args)) {
                faults.push(format!("{scope} {wrong}: {said:?}"));
            }
        }
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));

    run_git(&repo, &["checkout", "-q", "-f", "feature"]);
    run_git(&repo, &["reset", "-q", "--hard"]);
    for scope in scopes() {
        let args = with(&scope, &json!({"root": repo, "paths": ["top.txt"]}));
        assert_eq!(call(&ctx, "git_diff", &args), Ok(String::new()), "{scope}");
    }
    run_git(&repo, &["rm", "-q", "top.txt"]);
    run_git(&repo, &["commit", "-q", "-m", "gone"]);
    let args = json!({"root": repo, "paths": ["top.txt"], "base": "main"});
    let said = call(&ctx, "git_diff", &args);
    assert_eq!(
        said.as_deref().map(files_in),
        Ok(vec!["top.txt"]),
        "{said:?}"
    );
}

/// A list written as text, and a path with the `a/` or `b/` of a diff's header,
/// are refused with what to write instead, which is then answered.
#[test]
fn a_near_miss_is_told_what_to_write() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, ctx) = changed_repo(tmp.path());
    let whole = repo.join("sub/in.txt").display().to_string();
    let mut faults = Vec::new();
    for (root, paths, write) in [
        ("", json!("[\"top.txt\"]"), "[\"top.txt\"]"),
        ("", json!("[\"top.txt\", \"sub\"]"), "[\"top.txt\",\"sub\"]"),
        ("", json!(["b/top.txt"]), "top.txt"),
        ("", json!(["a/sub/in.txt"]), "sub/in.txt"),
        // A header's names are by the top, whatever the `root` is.
        ("sub", json!(["b/sub/in.txt"]), &whole),
        ("sub", json!(["sub/in.txt"]), &whole),
    ] {
        let args = json!({"root": repo.join(root), "paths": paths});
        let said = call(&ctx, "git_diff", &args);
        if !said
            .as_ref()
            .is_err_and(|why| why.contains(&format!("`{write}`")))
        {
            faults.push(format!("{paths} from {root:?}: {said:?}"));
        }
        let better = serde_json::from_str(write).unwrap_or_else(|_| json!([write]));
        let said = call(&ctx, "git_diff", &with(&args, &json!({"paths": better})));
        assert!(
            said.is_ok_and(|diff| !files_in(&diff).is_empty()),
            "{write}"
        );
    }
    // A real folder of that name is itself.
    std::fs::create_dir(repo.join("b")).unwrap();
    std::fs::write(repo.join("b/top.txt"), "mine\n").unwrap();
    let args = json!({"root": repo, "paths": ["b/top.txt"]});
    let said = call(&ctx, "git_diff", &args);
    assert!(said.is_ok_and(|diff| diff.contains("+mine")));
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

/// A path in another worktree inside this one, or in a submodule, is refused
/// with the `root` to pass, as this worktree's diff has none of its changes.
/// The submodule itself is this repository's.
#[test]
fn a_path_in_a_repository_inside_is_refused_with_its_root() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, ctx) = changed_repo(tmp.path());
    let worktree = repo.join(".claude/worktrees/x");
    let made = worktree.display().to_string();
    run_git(&repo, &["worktree", "add", "-q", "-b", "x", &made]);
    let module = repo.join("module");
    std::fs::create_dir(&module).unwrap();
    run_git(&module, &["init", "-q", "--initial-branch=main"]);
    std::fs::write(module.join("top.txt"), "one\n").unwrap();
    run_git(&module, &["add", "."]);
    run_git(&module, &["commit", "-q", "-m", "first"]);
    run_git(&repo, &["add", "module"]);
    run_git(&repo, &["commit", "-q", "-m", "module"]);
    let mut faults = Vec::new();
    for inside in [&worktree, &module] {
        std::fs::write(inside.join("top.txt"), "mine\n").unwrap();
        let whole = inside.join("top.txt").display().to_string();
        let by_top = whole
            .strip_prefix(&format!("{}/", repo.display()))
            .unwrap()
            .to_string();
        let root = inside.display().to_string();
        for scope in scopes() {
            for path in [&whole, &by_top] {
                let args = with(&scope, &json!({"root": repo, "paths": [path]}));
                match call(&ctx, "git_diff", &args) {
                    Err(why) if why.contains(&format!("`{root}`")) && why.contains(path) => {}
                    said => faults.push(format!("{scope} {path}: {said:?}")),
                }
            }
        }
        let args = json!({"root": root, "paths": [whole]});
        let said = call(&ctx, "git_diff", &args);
        assert!(said.is_ok_and(|diff| diff.contains("+mine")), "{root}");
    }
    let said = call(&ctx, "git_diff", &json!({"root": repo, "paths": [made]}));
    if said.is_ok() {
        faults.push(format!("the worktree's own folder: {said:?}"));
    }
    let args = json!({"root": repo, "paths": ["module"], "base": "main"});
    let said = call(&ctx, "git_diff", &args);
    if !said.as_ref().is_ok_and(|diff| diff.contains("module")) {
        faults.push(format!("the submodule itself: {said:?}"));
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

/// Outside every repository there is nothing to read, which isn't "no
/// changes". A repository with no commit has an empty history.
#[test]
fn a_folder_in_no_repository_is_named() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, ctx) = changed_repo(tmp.path());
    let unborn = tmp.path().join("unborn");
    std::fs::create_dir_all(&unborn).unwrap();
    run_git(&unborn, &["init", "-q", "--initial-branch=main"]);
    let outside = std::fs::canonicalize(tmp.path().join("focused")).unwrap();
    let mut faults = Vec::new();
    for (tool, empty) in [("git_status", "[]"), ("git_log", "[]"), ("git_diff", "")] {
        for args in [json!({}), json!({"root": outside})] {
            match call(&ctx, tool, &args) {
                Err(why) if why.contains("focused") && why.contains("git repository") => {}
                said => faults.push(format!("{tool} {args}: {said:?}")),
            }
        }
        let said = call(&ctx, tool, &json!({"root": unborn}));
        assert_eq!(said.as_deref(), Ok(empty), "{tool} of no commit");
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

/// `git_status` lists its files by path, as `git status` does, so that two
/// calls on the same tree give the same answer (#2790).
#[test]
fn git_status_lists_its_files_by_path() {
    let tmp = tempfile::tempdir().unwrap();
    let (repo, ctx) = changed_repo(tmp.path());
    // Enough files that a chance order is never the sorted one.
    for n in 0..24 {
        std::fs::write(repo.join(format!("new-{n:02}.txt")), "new\n").unwrap();
    }
    let text = call(&ctx, "git_status", &json!({"root": repo})).expect("a status");
    let rows: Vec<Value> = serde_json::from_str(&text).unwrap();
    let paths: Vec<&str> = rows
        .iter()
        .map(|row| row["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths.len(), 27, "premise: {paths:?}");
    let mut sorted = paths.clone();
    sorted.sort_unstable();
    assert_eq!(paths, sorted);
}
