//! #1977: every string an MCP answer carries that spyc didn't write reaches
//! the agent cleaned. A tab's label, a scope claim's note and PR, and a
//! file's, a branch's and a commit's text each hold a C1 control, a bidi
//! override and a zero-width space, and are read back through each tool over
//! the wire. Where they are stored they stay as given.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};

use super::*;
use crate::git::test_support::run_git;
use crate::mcp::test_support::Conn;

/// A C1 CSI, a bidi override, a zero-width space and an escape, as a
/// program, another agent or a file's name can carry them.
const HOSTILE: &str = "\u{9b}31m\u{202e}\u{200b}\u{1b}[2Jevil";

/// The same, as git takes it in a branch's or an author's name, which holds
/// no ASCII control.
const HOSTILE_NAME: &str = "b\u{9b}\u{202e}\u{200b}evil";

/// A character an answer never holds as itself.
fn raw(c: char) -> bool {
    c.is_control() || spyc_jar::clean::unseen(c)
}

/// Every string in `answer`, its keys included.
fn strings(answer: &Value, out: &mut Vec<String>) {
    match answer {
        Value::String(text) => out.push(text.clone()),
        Value::Array(items) => items.iter().for_each(|item| strings(item, out)),
        Value::Object(fields) => {
            for (key, value) in fields {
                out.push(key.clone());
                strings(value, out);
            }
        }
        _ => {}
    }
}

/// What is wrong with `tool`'s `answer`: a string holding a raw character,
/// or none holding the hostile text escaped, which would make the check empty.
fn faults(tool: &str, answer: &Value) -> Vec<String> {
    let mut all = Vec::new();
    strings(answer, &mut all);
    let mut out: Vec<String> = all
        .iter()
        .filter(|text| text.chars().any(raw))
        .map(|text| format!("{tool} answers raw: {text:?}"))
        .collect();
    if out.is_empty() && !all.iter().any(|text| text.contains(r"\u{202e}")) {
        out.push(format!("premise: {tool} carries no hostile text: {answer}"));
    }
    out
}

/// A repo whose branch, commit, author and files carry hostile text, with a
/// linked worktree, open in a project with two `cat` tabs labelled with it.
struct Hostile {
    app: App,
    repo: PathBuf,
    linked: PathBuf,
    panes: Vec<String>,
}

fn with_hostile(test: impl FnOnce(&mut Hostile)) {
    let tmp = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(tmp.path()).unwrap();
    let (state_dir, repo) = (base.join("state"), base.join("repo"));
    for dir in [&state_dir, &repo] {
        std::fs::create_dir_all(dir).unwrap();
    }
    run_git(
        &repo,
        &["init", "-q", &format!("--initial-branch={HOSTILE_NAME}")],
    );
    std::fs::write(
        repo.join(format!("{HOSTILE}.txt")),
        format!("needle {HOSTILE}\n"),
    )
    .unwrap();
    run_git(&repo, &["add", "."]);
    run_git(
        &repo,
        &[
            "commit",
            "-q",
            "-m",
            &format!("subject {HOSTILE}"),
            &format!("--author={HOSTILE_NAME} <a@example.com>"),
        ],
    );
    std::fs::write(repo.join(format!("new {HOSTILE}.txt")), "").unwrap();
    let linked = base.join("linked");
    run_git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "linked",
            &linked.display().to_string(),
        ],
    );
    crate::state::with_state_root(&state_dir, || {
        let mut app = App::test_app(repo.clone());
        let project = app.state.active;
        app.ready_test_project(project, &repo);
        let mut panes = Vec::new();
        for _ in 0..2 {
            panes.push(app.open_tab_in_project(project, &repo));
            let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
            tabs.active_info_mut().relabel(HOSTILE);
        }
        app.state.session_name = Some(HOSTILE.into());
        app.write_context();
        test(&mut Hostile {
            app,
            repo,
            linked,
            panes,
        });
    });
}

impl Hostile {
    /// Drive `client` over one real connection, its commands served by the
    /// loop's own drain, worktree jobs landed and scope waits settled.
    fn wire<T: Send>(&mut self, client: impl FnOnce(&mut Conn) -> T + Send) -> T {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut conn = Conn::open(self.app.view.project().context_path.clone(), tx);
        let mut ctx = RunCtx::for_test();
        let app = &mut self.app;
        std::thread::scope(|s| {
            let client = s.spawn(move || client(&mut conn));
            while !client.is_finished() {
                if let Ok(req) = rx.recv_timeout(Duration::from_millis(5)) {
                    ctx.mcp_pending.push(req);
                    app.drain_mcp_pending(&mut ctx);
                }
                app.apply_worktree_outcomes();
                app.apply_file_outcomes();
                app.settle_gone_columns();
                app.settle_folder_answers();
                // A parked scope wait is settled at its own deadline, which
                // the loop's clock would reach.
                let due = app.runtime.scope_waiters.iter().map(|w| w.deadline).max();
                if let Some(due) = due {
                    app.settle_scope_waiters(due, &mut ctx);
                }
            }
            while let Ok(req) = rx.try_recv() {
                ctx.mcp_pending.push(req);
                app.drain_mcp_pending(&mut ctx);
            }
            client.join().expect("the client finishes")
        })
    }

    /// The answers tab `pane`'s agent gets to `calls`, each by its tool.
    fn answers(&mut self, pane: usize, calls: Vec<(&'static str, Value)>) -> Vec<(String, Value)> {
        let pane = self.panes[pane].clone();
        self.wire(move |c| {
            c.initialize(Some(&pane));
            calls
                .into_iter()
                .map(|(tool, args)| (tool.to_string(), c.tool(tool, args)))
                .collect()
        })
    }
}

/// Every tool's answer carries the hostile text escaped, never raw: a tab's
/// label, another tab's scope claim, a lock's reason, file, branch and
/// commit names, a path echoed in an error, and the context resource.
#[test]
fn every_answer_carries_text_spyc_did_not_write_cleaned() {
    with_hostile(|h| {
        let repo = h.repo.display().to_string();
        let linked = h.linked.display().to_string();
        let mut answers = Vec::new();
        // The second tab's merging claim, which the first tab's calls meet.
        h.answers(
            1,
            vec![(
                "register_scope",
                json!({"paths": [HOSTILE], "intent": "merging", "pr": HOSTILE, "note": HOSTILE}),
            )],
        );
        answers.extend(h.answers(
            0,
            vec![
                ("get_spyc_context", json!({})),
                ("report_status", json!({"status": "working"})),
                ("search_paths", json!({"query": ""})),
                ("search_content", json!({"pattern": "needle"})),
                ("git_status", json!({})),
                ("git_log", json!({})),
                ("claim_worktree", json!({"path": linked, "reason": HOSTILE})),
                ("list_worktrees", json!({})),
                (
                    "register_scope",
                    json!({"paths": [HOSTILE], "intent": "editing"}),
                ),
                ("list_scopes", json!({})),
                (
                    "wait_for_scope_clear",
                    json!({"paths": [HOSTILE], "timeout_ms": 1}),
                ),
                ("navigate_to", json!({"path": repo})),
                (
                    "get_file_content",
                    json!({"path": format!("missing {HOSTILE}")}),
                ),
                (
                    "open_worktree",
                    json!({"path": format!("{repo}/missing {HOSTILE}")}),
                ),
                (
                    "create_worktree",
                    json!({"branch": format!("{HOSTILE_NAME}2")}),
                ),
                ("get_pane_info", json!({"all": true})),
            ],
        ));
        let pane = h.panes[0].clone();
        let (resource, unknown) = h.wire(move |c| {
            c.initialize(Some(&pane));
            let read = c.call("resources/read", json!({"uri": "spyc://context"}));
            let text = read["result"]["contents"][0]["text"]
                .as_str()
                .unwrap_or_default();
            let context = serde_json::from_str(text).unwrap_or_else(|_| json!(text));
            let unknown = c.call("resources/read", json!({"uri": HOSTILE}));
            (context, unknown["error"]["message"].clone())
        });
        answers.push(("resources/read".into(), resource));
        answers.push(("resources/read's error".into(), unknown));
        let mut faults: Vec<String> = answers
            .iter()
            .flat_map(|(tool, answer)| faults(tool, answer))
            .collect();
        // An answer that left as JSON arrives as JSON: cleaning keeps it so.
        for (tool, answer) in &answers {
            let json = [
                "get_spyc_context",
                "search_paths",
                "search_content",
                "git_status",
                "git_log",
                "list_worktrees",
                "register_scope",
                "list_scopes",
                "navigate_to",
                "create_worktree",
                "get_pane_info",
                "resources/read",
            ];
            if json.contains(&tool.as_str()) && !(answer.is_array() || answer.is_object()) {
                faults.push(format!("{tool} no longer answers JSON: {answer}"));
            }
        }
        assert!(faults.is_empty(), "{}", faults.join("\n"));
        // Stored as given: the scope claims and the tab's label.
        let claims = &h.app.state.scope_registry;
        assert!(
            claims.iter().all(|c| c.owner_label == HOSTILE),
            "{claims:?}"
        );
        assert_eq!(claims[0].note.as_deref(), Some(HOSTILE), "{claims:?}");
        let tabs = h.app.runtime.project().pane_tabs.as_ref().unwrap();
        assert_eq!(
            tabs.tabs()[0]
                .info
                .label
                .as_given(crate::pane::tabs::AsGiven::ForTest),
            HOSTILE,
            "the label is kept as given"
        );
    });
}

/// The answers that name a worktree's path back: `release_worktree`,
/// `remove_worktree` and `clean_worktree` on a worktree whose path and
/// branch carry hostile text each answer it escaped, and each does its work.
#[test]
fn a_worktree_answer_names_a_hostile_path_cleaned() {
    with_hostile(|h| {
        let base = h.repo.parent().unwrap().to_path_buf();
        let mut trees = Vec::new();
        for tag in ["rel", "rm", "cl"] {
            let path = base.join(format!("{tag} {HOSTILE}"));
            let branch = format!("{HOSTILE_NAME}{tag}");
            let at = path.display().to_string();
            run_git(&h.repo, &["worktree", "add", "-q", "-b", &branch, &at]);
            trees.push(path);
        }
        let paths: Vec<String> = trees.iter().map(|p| p.display().to_string()).collect();
        let pane = h.panes[0].clone();
        let steps = h.wire(move |c| {
            c.initialize(Some(&pane));
            [
                ("claim_worktree", json!({"path": paths[0], "reason": "r"})),
                ("release_worktree", json!({"path": paths[0]})),
                ("remove_worktree", json!({"path": paths[1]})),
                ("clean_worktree", json!({"path": paths[2]})),
            ]
            .into_iter()
            .map(|(tool, args)| (tool, reply(c, tool, args)))
            .collect::<Vec<_>>()
        });
        let mut found = Vec::new();
        for (tool, (error, answer)) in &steps {
            if *error {
                found.push(format!("{tool} failed: {answer}"));
            }
            found.extend(faults(tool, answer));
        }
        if !trees[0].is_dir() {
            found.push(format!("release_worktree took {:?} away", trees[0]));
        }
        for gone in &trees[1..] {
            if gone.exists() {
                found.push(format!("{gone:?} is still there"));
            }
        }
        assert!(found.is_empty(), "{}", found.join("\n"));
    });
}

/// A repo on `branch` with `files` committed, open in a project with two
/// `cat` tabs labelled `label`.
fn with_repo(branch: &str, files: &[(&str, &str)], label: &str, test: impl FnOnce(&mut Hostile)) {
    let tmp = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(tmp.path()).unwrap();
    let (state_dir, repo) = (base.join("state"), base.join("repo"));
    for dir in [&state_dir, &repo] {
        std::fs::create_dir_all(dir).unwrap();
    }
    run_git(
        &repo,
        &["init", "-q", &format!("--initial-branch={branch}")],
    );
    for (name, content) in files {
        let path = repo.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }
    run_git(&repo, &["add", "."]);
    run_git(
        &repo,
        &["commit", "-q", "-m", "files", "--author=t <t@example.com>"],
    );
    crate::state::with_state_root(&state_dir, || {
        let mut app = App::test_app(repo.clone());
        let project = app.state.active;
        app.ready_test_project(project, &repo);
        let mut panes = Vec::new();
        for _ in 0..2 {
            panes.push(app.open_tab_in_project(project, &repo));
            let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
            tabs.active_info_mut().relabel(label);
        }
        app.write_context();
        test(&mut Hostile {
            app,
            linked: repo.clone(),
            repo,
            panes,
        });
    });
}

/// `tool`'s answer to `args`: whether it is an error, and its text, parsed
/// when it is JSON.
fn reply(c: &mut Conn, tool: &str, args: Value) -> (bool, Value) {
    let resp = c.call("tools/call", json!({"name": tool, "arguments": args}));
    let text = resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("{resp}"))
        .to_string();
    let error = resp["result"]["isError"].as_bool().unwrap_or(false);
    (
        error,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
}

/// An emoji sequence joined by U+200D.
const WOMAN_TECHNOLOGIST: &str = "\u{1F469}\u{200D}\u{1F4BB}";

/// A Persian word with U+200C inside it.
const PERSIAN: &str = "\u{0645}\u{06CC}\u{200C}\u{062E}\u{0648}\u{0627}\u{0647}\u{0645}";

/// A name with one or two joiners between letters comes back as it is on
/// disk, so an agent hands it back and it works: a file read by the name
/// `search_paths` gave, a worktree made, claimed, read in, released and
/// removed by the path `create_worktree` gave. Three joiners in a row, or one
/// at either end, come back escaped; runs of spaces are kept.
#[test]
fn a_name_with_a_joiner_round_trips_through_every_tool() {
    let zwj = format!("zwj-{WOMAN_TECHNOLOGIST}.txt");
    let persian = format!("persian-{PERSIAN}.txt");
    let spaced = "  two  spaces .txt";
    let files = [
        (zwj.as_str(), "zwj file\n"),
        (persian.as_str(), "persian file\n"),
        (spaced, "spaced file\n"),
        ("zwj3-a\u{200D}\u{200D}\u{200D}b.txt", ""),
        ("\u{200D}lead.txt", ""),
        ("trail\u{200D}", ""),
    ];
    with_repo("main", &files, "agent", |h| {
        let pane = h.panes[0].clone();
        let branch = format!("wt-{WOMAN_TECHNOLOGIST}");
        let names = [zwj.clone(), persian.clone(), spaced.to_owned()];
        let (steps, made) = h.wire(move |c| {
            c.initialize(Some(&pane));
            let mut steps: Vec<(String, bool, Value)> = Vec::new();
            let mut step = |c: &mut Conn, what: &str, tool: &str, args: Value| {
                let (error, answer) = reply(c, tool, args);
                steps.push((what.to_owned(), error, answer.clone()));
                answer
            };
            step(c, "search_paths", "search_paths", json!({"query": ""}));
            for name in &names {
                step(c, name, "get_file_content", json!({"path": name}));
            }
            let created = step(
                c,
                "create_worktree",
                "create_worktree",
                json!({"branch": branch}),
            );
            let path = created["path"].as_str().unwrap_or_default().to_owned();
            let made = (path.clone(), std::path::Path::new(&path).is_dir());
            step(
                c,
                "claim_worktree",
                "claim_worktree",
                json!({"path": path, "reason": "r"}),
            );
            step(c, "list_worktrees", "list_worktrees", json!({}));
            step(
                c,
                "get_file_content in the worktree",
                "get_file_content",
                json!({"path": names[0], "root": path}),
            );
            step(
                c,
                "release_worktree",
                "release_worktree",
                json!({"path": path}),
            );
            step(
                c,
                "remove_worktree",
                "remove_worktree",
                json!({"path": path}),
            );
            (steps, made)
        });
        let mut faults: Vec<String> = steps
            .iter()
            .filter(|(_, error, _)| *error)
            .map(|(what, _, answer)| format!("{what} failed: {answer}"))
            .collect();
        let answer = |what: &str| {
            steps
                .iter()
                .find(|(w, _, _)| w == what)
                .map_or(Value::Null, |(_, _, a)| a.clone())
        };
        let listed = answer("search_paths");
        let has = |want: &str| {
            listed
                .as_array()
                .is_some_and(|a| a.iter().any(|p| p == want))
        };
        for want in [
            zwj.as_str(),
            persian.as_str(),
            spaced,
            r"zwj3-a\u{200d}\u{200d}\u{200d}b.txt",
            r"\u{200d}lead.txt",
            r"trail\u{200d}",
        ] {
            if !has(want) {
                faults.push(format!("search_paths doesn't answer {want:?}: {listed}"));
            }
        }
        for (name, content) in [
            (zwj.as_str(), "zwj file\n"),
            (persian.as_str(), "persian file\n"),
            (spaced, "spaced file\n"),
            ("get_file_content in the worktree", "zwj file\n"),
        ] {
            if answer(name) != content {
                faults.push(format!("{name:?} read {}", answer(name)));
            }
        }
        let created = answer("create_worktree");
        if created["branch"] != format!("wt-{WOMAN_TECHNOLOGIST}") || !made.1 {
            faults.push(format!(
                "create_worktree answered {created}, a path on disk: {}",
                made.1
            ));
        }
        let worktrees = answer("list_worktrees");
        let listed_wt = worktrees.as_array().is_some_and(|all| {
            all.iter()
                .any(|w| w["path"] == made.0 && w["branch"] == format!("wt-{WOMAN_TECHNOLOGIST}"))
        });
        if !listed_wt {
            faults.push(format!(
                "list_worktrees doesn't list it as made: {worktrees}"
            ));
        }
        if std::path::Path::new(&made.0).exists() {
            faults.push(format!("remove_worktree left {}", made.0));
        }
        assert!(faults.is_empty(), "{}", faults.join("\n"));
    });
}

/// A path, a name or an id an answer carries is escaped, never cut. A
/// 300-character tab label, branch, file path, scope note and PR come back
/// whole from every tool that answers them.
#[test]
fn nothing_an_answer_carries_is_cut() {
    let label = format!("label-{}", "l".repeat(294));
    let branch = format!("{}/{}/{}", "b".repeat(100), "c".repeat(99), "d".repeat(99));
    let file = format!(
        "{}/{}/{}.txt",
        "p".repeat(100),
        "q".repeat(100),
        "r".repeat(94)
    );
    let note = format!("note {}", "n".repeat(295));
    let pr = format!("pr {}", "s".repeat(297));
    let made = format!("{}/{}/{}", "w".repeat(100), "x".repeat(99), "y".repeat(99));
    for long in [&label, &branch, &file, &note, &pr, &made] {
        assert_eq!(long.chars().count(), 300, "premise: {long}");
    }
    with_repo(&branch, &[(file.as_str(), "v1\n")], &label, |h| {
        std::fs::write(h.repo.join(&file), "v2\n").unwrap();
        h.answers(
            1,
            vec![(
                "register_scope",
                json!({"paths": [file], "intent": "merging", "pr": pr, "note": note}),
            )],
        );
        let answers = h.answers(
            0,
            vec![
                ("get_spyc_context", json!({})),
                ("report_status", json!({"status": "working"})),
                ("search_paths", json!({"query": ""})),
                ("git_status", json!({})),
                ("list_worktrees", json!({})),
                (
                    "register_scope",
                    json!({"paths": [file], "intent": "editing"}),
                ),
                ("list_scopes", json!({})),
                (
                    "wait_for_scope_clear",
                    json!({"paths": [file], "timeout_ms": 1}),
                ),
                ("create_worktree", json!({"branch": made})),
            ],
        );
        let (label, branch, file) = (label.as_str(), branch.as_str(), file.as_str());
        let (note, pr, made) = (note.as_str(), pr.as_str(), made.as_str());
        let wants: [(&str, Vec<&str>); 9] = [
            ("get_spyc_context", vec![label, branch]),
            ("report_status", vec![label]),
            ("search_paths", vec![file]),
            ("git_status", vec![file]),
            ("list_worktrees", vec![branch]),
            ("register_scope", vec![label, pr, file]),
            ("list_scopes", vec![label, note, pr, file]),
            ("wait_for_scope_clear", vec![label, file]),
            ("create_worktree", vec![made]),
        ];
        let mut faults = Vec::new();
        for ((tool, answer), (want_tool, wants)) in answers.iter().zip(&wants) {
            assert_eq!(tool, want_tool, "premise: the answers are in order");
            let text = answer
                .as_str()
                .map_or_else(|| answer.to_string(), str::to_owned);
            for want in wants {
                if !text.contains(want) {
                    faults.push(format!("{tool} cuts {}…: {text}", &want[..12]));
                }
            }
        }
        assert!(faults.is_empty(), "{}", faults.join("\n"));
    });
}

/// `git_diff`'s patch keeps the files' lines as they are, and the names spyc
/// writes around them, in the `diff --git`, `---`/`+++`, rename and
/// `Binary files` lines, are cleaned. (The `Submodule` line's name is
/// `mcp::readers`' unit test's to read.)
#[test]
fn a_diff_keeps_the_files_lines_raw_and_cleans_the_names_around_them() {
    with_hostile(|h| {
        let name = format!("{HOSTILE}.txt");
        std::fs::write(h.repo.join(&name), format!("changed {HOSTILE}\n")).unwrap();
        std::fs::write(h.repo.join(format!("bin {HOSTILE}.bin")), [0u8, 1, 2, 3]).unwrap();
        let mut answers = h.answers(0, vec![("git_diff", json!({}))]);
        std::fs::write(h.repo.join(&name), format!("needle {HOSTILE}\n")).unwrap();
        run_git(&h.repo, &["mv", &name, &format!("ren {HOSTILE}.txt")]);
        answers.extend(h.answers(0, vec![("git_diff", json!({"cached": true}))]));
        let patch: String = answers
            .iter()
            .map(|(_, a)| a.as_str().unwrap_or_default())
            .collect();
        let prefixes = [
            "diff --git ",
            "--- ",
            "+++ ",
            "rename from ",
            "rename to ",
            "Binary files ",
        ];
        let headers: Vec<&str> = patch
            .lines()
            .filter(|line| prefixes.iter().any(|p| line.starts_with(p)))
            .collect();
        let mut faults: Vec<String> = headers
            .iter()
            .filter(|line| {
                line.chars().any(raw) || (line.contains("evil") && !line.contains(r"\u{202e}"))
            })
            .map(|line| format!("a header isn't cleaned: {line:?}"))
            .collect();
        for prefix in prefixes {
            if !headers.iter().any(|line| line.starts_with(prefix)) {
                faults.push(format!("premise: no {prefix:?} line in {patch:?}"));
            }
        }
        for line in [
            format!("-needle {HOSTILE}\n"),
            format!("+changed {HOSTILE}\n"),
        ] {
            if !patch.contains(&line) {
                faults.push(format!("the file's line {line:?} isn't raw in {patch:?}"));
            }
        }
        assert!(faults.is_empty(), "{}", faults.join("\n"));
    });
}
