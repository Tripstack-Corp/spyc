//! #1994: a name an answer carried, handed back to a tool, names the same
//! file. An answer writes U+202E as `\u{202e}`, and a name that holds those
//! eight characters itself apart from it, so a tool reads either back.

use std::sync::mpsc;

use super::*;
use crate::mcp::protocol::{Caller, dispatch_for};
use crate::mcp_cmd::{McpRequest, McpResponse};

/// Run `test` with a context file for a project at a directory holding
/// `files`, each a name and its text, every one picked and in the inventory.
pub(super) fn with_project(files: &[(&str, &str)], test: impl FnOnce(&Path)) {
    let dir = tempfile::tempdir().unwrap();
    with_project_at(dir.path(), files, test);
}

/// [`with_project`], the project at `root`, a directory that is there.
fn with_project_at(root: &Path, files: &[(&str, &str)], test: impl FnOnce(&Path)) {
    let root = root.canonicalize().unwrap();
    std::fs::create_dir(root.join(".git")).unwrap();
    for (name, text) in files {
        std::fs::write(root.join(name), text).unwrap();
    }
    let ctx_path = context::context_path(&root);
    let all: Vec<PathBuf> = files.iter().map(|(name, _)| root.join(name)).collect();
    context::write_context_file(
        &ctx_path,
        &context::SpycContext {
            root: root.clone(),
            cwd: root.clone(),
            cursor_file: None,
            picks: all.clone(),
            inventory: all,
            filter: None,
            git_branch: None,
            project_home: Some(root.clone()),
            search_root: Some(root),
            on_another_host: None,
            session_name: String::new(),
            pid: 0,
            version: String::new(),
            archive_mounts: Vec::new(),
        },
    )
    .unwrap();
    test(&ctx_path);
}

/// The text `tool` answers for `arguments`.
pub(super) fn call(
    ctx_path: &Path,
    tx: Option<&mpsc::Sender<McpRequest>>,
    tool: &str,
    arguments: &Value,
) -> String {
    let msg = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                     "params": {"name": tool, "arguments": arguments}});
    let mut out = Vec::new();
    let caller = &mut Caller::default();
    dispatch_for(&mut out, &msg.to_string(), ctx_path, tx, caller).unwrap();
    let answer = parse_response(&out);
    answer["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("{tool} answered no text: {answer}"))
        .to_string()
}

/// Names that differ only in an escape and what it spells, each answered
/// apart from the others and each reading its own file when handed back.
#[test]
fn a_name_an_answer_escaped_and_the_name_its_escape_spells_each_read_back() {
    let files = [
        ("note \u{202e}.txt", "the real one\n"),
        (r"note \u{202e}.txt", "a decoy\n"),
        (r"note \u{5c}u{202e}.txt", "a decoy's decoy\n"),
        ("note \\\u{202e}.txt", "a backslash, then the character\n"),
        (r"note \u{zz} \n \.txt", "no escape at all\n"),
    ];
    with_project(&files, |ctx_path| {
        let names = call(ctx_path, None, "search_paths", &json!({"query": "note"}));
        let mut names: Vec<String> = serde_json::from_str(&names).unwrap();
        assert_eq!(names.len(), files.len(), "{names:?}");
        let mut read: Vec<String> = names
            .iter()
            .map(|name| call(ctx_path, None, "get_file_content", &json!({"path": name})))
            .collect();
        names.sort();
        names.dedup();
        assert_eq!(
            names.len(),
            files.len(),
            "two names answered alike: {names:?}"
        );
        assert!(
            !names.iter().any(|n| n.contains('\u{202e}')),
            "a name left raw: {names:?}"
        );
        read.sort();
        let mut texts = files.map(|(_, text)| text.to_string());
        texts.sort();
        assert_eq!(read, texts, "a name handed back read another file");
    });
}

/// A `root` handed back as an answer wrote it names that directory, never one
/// beside it whose name spells the escape.
#[test]
fn a_root_an_answer_escaped_reads_back() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let real = base.join("proj \u{202e}");
    let decoy = base.join(r"proj \u{202e}");
    for root in [&real, &decoy] {
        std::fs::create_dir(root).unwrap();
    }
    std::fs::write(decoy.join("needle-decoy.txt"), "").unwrap();
    with_project_at(&real, &[("needle-real.txt", "")], |ctx_path| {
        let context = call(ctx_path, None, "get_spyc_context", &json!({}));
        let context: Value = serde_json::from_str(&context).unwrap();
        let answered = &context["project_home"];
        assert!(
            answered.as_str().unwrap().ends_with(r"proj \u{202e}"),
            "premise: the answer escapes the root: {answered}"
        );
        let args = json!({"query": "needle", "root": answered});
        let found = call(ctx_path, None, "search_paths", &args);
        let found: Vec<String> = serde_json::from_str(&found)
            .unwrap_or_else(|e| panic!("the root handed back is refused: {found} ({e})"));
        assert_eq!(found, ["needle-real.txt"]);
    });
}

/// Every argument that names a file, a directory or a branch is read so, for
/// the tools the loop serves too, and no other: a search pattern keeps its
/// own escapes, and a note is kept as given.
#[test]
fn each_argument_that_names_something_is_read_back_and_no_other_is() {
    let (tx, rx) = mpsc::channel::<McpRequest>();
    let (seen_tx, seen) = mpsc::channel();
    std::thread::spawn(move || {
        for McpRequest { command, reply, .. } in rx {
            let _ = seen_tx.send(command);
            let _ = reply.send(McpResponse::Ok {
                message: "{}".into(),
            });
        }
    });
    let (given, name) = (r"a\u{202e}b", "a\u{202e}b");
    with_project(&[("a.b", "x.y\n"), ("axb", "xzy\n")], |ctx_path| {
        for (tool, arguments) in [
            ("navigate_to", json!({"path": given})),
            ("open_worktree", json!({"path": given})),
            ("remove_worktree", json!({"path": given})),
            ("pick_files", json!({"patterns": [given]})),
            ("create_worktree", json!({"branch": given, "base": given})),
            (
                "register_scope",
                json!({"paths": [given], "intent": "editing", "note": given}),
            ),
        ] {
            call(ctx_path, Some(&tx), tool, &arguments);
            let command = seen
                .try_iter()
                .find(|c| !matches!(c, McpCommand::ToolCalled { .. }))
                .unwrap_or_else(|| panic!("{tool} sent the loop nothing"));
            match command {
                McpCommand::NavigateTo { path }
                | McpCommand::OpenWorktree { path }
                | McpCommand::RemoveWorktree { path } => assert_eq!(path, name, "{tool}"),
                McpCommand::PickFiles { patterns } => assert_eq!(patterns, [name], "{tool}"),
                McpCommand::CreateWorktree { branch, base, .. } => {
                    assert_eq!((branch.as_str(), base.as_deref()), (name, Some(name)));
                }
                McpCommand::RegisterScope { paths, note, .. } => {
                    assert_eq!(paths, [name], "{tool}");
                    assert_eq!(note.as_deref(), Some(given), "a note is no name");
                }
                other => panic!("{tool} sent {other:?}"),
            }
        }
        // `\u{2e}` is a literal dot to the pattern, and would be any
        // character were it read as one first.
        let dot = json!({"pattern": r"x\u{2e}y"});
        let hits = call(ctx_path, None, "search_content", &dot);
        let hits: Vec<Value> = serde_json::from_str(&hits).unwrap();
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0]["path"], "a.b");
    });
}
