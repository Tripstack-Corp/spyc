//! #1977: an MCP answer leaves spyc only through `src/mcp/framing.rs`, which
//! cleans every string in it (`mcp::answer`), save the bytes of a file an
//! agent asked to read. Over the production half of every `.rs` file under
//! `src/mcp/`:
//!
//! - `send_tool_result`, `send_tool_error` and `send_error` each call
//!   `answer::cleaned`, and so does `resources/read`'s handler;
//! - `send_tool_text`, which builds a tool's answer, is private to framing
//!   and called only by those two and `send_file_bytes`;
//! - every call of `send_file_bytes`, which sends what it is handed as it is,
//!   of `send_result` and `send_message`, and every `"jsonrpc"` message
//!   built, is one [`WRITES`] lists by its file and function, with what it
//!   carries, and the count in each is the one listed.
//!
//! A new answer, or a new way out, fails here until it is listed: one that
//! carries text spyc didn't write goes through `send_tool_result` instead.
//! The scan matches words, so a writer reached another way (a function value,
//! a macro that builds the frame) passes; the harness test
//! `app::harness_tests::mcp_answers` reads every tool's answer over the wire.

use crate::shown_guard::{Source, find_all, ident, sources_in};

/// Each place an answer, or a message, is written outside a tool's cleaned
/// answer: what is called or built, the file and function it is in, how many
/// times, and what it carries.
const WRITES: &[(&str, &str, &str, usize, &str)] = &[
    (
        "send_file_bytes(",
        "src/mcp/protocol.rs",
        "handle_tools_call",
        3,
        "`get_file_content`'s text, from a file or a mounted archive's member, and `git_diff`'s patch: a file's bytes",
    ),
    (
        "send_result(",
        "src/mcp/framing.rs",
        "send_tool_text",
        1,
        "a tool's answer, cleaned by its caller, or a file's bytes",
    ),
    (
        "send_result(",
        "src/mcp/protocol.rs",
        "dispatch_for",
        2,
        "`ping`'s empty answer and `spyc/behind`'s bool, which `spyc attach` reads",
    ),
    (
        "send_result(",
        "src/mcp/protocol.rs",
        "handle_initialize",
        1,
        "spyc's name, version and `SERVER_INSTRUCTIONS`",
    ),
    (
        "send_result(",
        "src/mcp/protocol.rs",
        "handle_resources_list",
        1,
        "spyc's one resource",
    ),
    (
        "send_result(",
        "src/mcp/protocol.rs",
        "handle_resources_read",
        1,
        "the context, cleaned by `answer::cleaned`",
    ),
    (
        "send_result(",
        "src/mcp/protocol.rs",
        "handle_tools_list",
        1,
        "`tool_schemas`, spyc's own",
    ),
    (
        "send_result(",
        "src/mcp/statusline.rs",
        "handle",
        1,
        "an empty acknowledgement to spyc's own statusline forwarder",
    ),
    (
        "send_result(",
        "src/mcp/protocol/control.rs",
        "request",
        2,
        "`spyc/upgrade`'s and `spyc/shutdown`'s answers, to spyc's own `attach` and `shutdown`",
    ),
    (
        "send_message(",
        "src/mcp/framing.rs",
        "send_result",
        1,
        "the frame of a result",
    ),
    (
        "send_message(",
        "src/mcp/framing.rs",
        "send_error",
        1,
        "the frame of an error, its message cleaned",
    ),
    (
        "send_message(",
        "src/mcp/mod.rs",
        "request_within",
        1,
        "a request to another spyc, not an answer",
    ),
    (
        "send_message(",
        "src/mcp/mod.rs",
        "report_status_to_socket",
        1,
        "the status hook's request, not an answer",
    ),
    (
        "send_message(",
        "src/mcp/follow.rs",
        "exchange",
        1,
        "the proxy's request to spyc's socket, not an answer",
    ),
    (
        "send_message(",
        "src/mcp/statusline.rs",
        "send_on",
        1,
        "the statusline forwarder's request, not an answer",
    ),
    (
        "\"jsonrpc\"",
        "src/mcp/framing.rs",
        "send_result",
        1,
        "a result's frame",
    ),
    (
        "\"jsonrpc\"",
        "src/mcp/framing.rs",
        "send_error",
        1,
        "an error's frame",
    ),
    (
        "\"jsonrpc\"",
        "src/mcp/mod.rs",
        "request_within",
        1,
        "a request to another spyc",
    ),
    (
        "\"jsonrpc\"",
        "src/mcp/mod.rs",
        "report_status_to_socket",
        1,
        "the status hook's request",
    ),
    (
        "\"jsonrpc\"",
        "src/mcp/server.rs",
        "inert_reply",
        2,
        "the inert server's constants, to an agent spyc didn't launch",
    ),
    (
        "\"jsonrpc\"",
        "src/mcp/server.rs",
        "proxy_following",
        1,
        "the proxy's own error when no spyc answers, spyc's text",
    ),
    (
        "\"jsonrpc\"",
        "src/mcp/statusline.rs",
        "send_on",
        1,
        "the statusline forwarder's request",
    ),
    (
        "\"jsonrpc\"",
        "src/mcp/protocol/control.rs",
        "write_answer",
        1,
        "`spyc/release`'s session id, to spyc's own `:attach project`",
    ),
];

/// Functions that clean what they send: each body calls `answer::cleaned`.
const CLEANING: &[(&str, &str)] = &[
    ("src/mcp/framing.rs", "send_tool_result"),
    ("src/mcp/framing.rs", "send_tool_error"),
    ("src/mcp/framing.rs", "send_error"),
    ("src/mcp/protocol.rs", "handle_resources_read"),
];

/// Where `fn name` is defined in `code`, at the `fn`.
fn definition(code: &[char], name: &str) -> Option<usize> {
    find_all(code, &format!("fn {name}"))
        .into_iter()
        .find(|&at| {
            code.get(at + 3 + name.chars().count())
                .is_none_or(|&c| !ident(c))
        })
}

/// The body of the function defined at `at`: from its first `{` to the
/// brace that closes it, literals and comments blanked.
fn body(code: &[char], at: usize) -> String {
    let open = (at..code.len())
        .find(|&i| code[i] == '{')
        .expect("a function has a body");
    let mut depth = 0;
    for (i, &c) in code.iter().enumerate().skip(open) {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return code[open..=i].iter().collect();
                }
            }
            _ => {}
        }
    }
    panic!("premise: an unclosed function body");
}

/// The function whose body holds `at`: the last `fn` before it.
fn enclosing(code: &[char], at: usize) -> String {
    let start = find_all(&code[..at], "fn ")
        .into_iter()
        .rev()
        .find(|&i| i == 0 || !ident(code[i - 1]))
        .map_or(at, |i| i + 3);
    code[start..].iter().take_while(|&&c| ident(c)).collect()
}

/// Each place `needle` is written in `file`, but a definition, by its
/// function. A literal is matched in the text, a call in the code.
fn writes(file: &Source, needle: &str) -> Vec<String> {
    let haystack = if needle.starts_with('"') {
        &file.text
    } else {
        &file.code
    };
    find_all(haystack, needle)
        .into_iter()
        .filter(|&at| at == 0 || !ident(haystack[at - 1]))
        .filter(|&at| !file.code[..at].ends_with(&['f', 'n', ' ']))
        .map(|at| enclosing(&file.code, at))
        .collect()
}

/// What is wrong with `files` against `writes` and `cleaning`.
fn faults(
    files: &[Source],
    listed: &[(&str, &str, &str, usize, &str)],
    cleaning: &[(&str, &str)],
) -> Vec<String> {
    let mut out = Vec::new();
    let mut needles: Vec<&str> = listed.iter().map(|w| w.0).collect();
    needles.sort_unstable();
    needles.dedup();
    for needle in needles {
        for file in files {
            let mut found = writes(file, needle);
            found.sort();
            let mut fns = found.clone();
            fns.dedup();
            for function in fns {
                let count = found.iter().filter(|f| **f == function).count();
                let entry = listed
                    .iter()
                    .find(|w| w.0 == needle && w.1 == file.path && w.2 == function);
                match entry {
                    None => out.push(format!(
                        "{}: {function} writes {needle} {count} times, and WRITES doesn't list it",
                        file.path
                    )),
                    Some(w) if w.3 != count => out.push(format!(
                        "{}: {function} writes {needle} {count} times, not the {} WRITES lists",
                        file.path, w.3
                    )),
                    Some(_) => {}
                }
            }
        }
    }
    for w in listed {
        let present = files
            .iter()
            .any(|f| f.path == w.1 && writes(f, w.0).iter().any(|function| function == w.2));
        if !present {
            out.push(format!(
                "WRITES lists {} in {}'s {}, which is gone",
                w.0, w.1, w.2
            ));
        }
    }
    for (path, function) in cleaning {
        let cleans = files
            .iter()
            .find(|f| f.path == *path)
            .and_then(|f| definition(&f.code, function).map(|at| body(&f.code, at)))
            .is_some_and(|body| body.contains("answer::cleaned("));
        if !cleans {
            out.push(format!("{path}: {function} doesn't clean what it sends"));
        }
    }
    let private = files
        .iter()
        .find(|f| f.path == "src/mcp/framing.rs")
        .and_then(|f| {
            let at = definition(&f.code, "send_tool_text")?;
            let line = f.code[..at]
                .iter()
                .rposition(|&c| c == '\n')
                .map_or(0, |i| i + 1);
            Some(f.code[line..at].iter().all(|c| c.is_whitespace()))
        })
        .unwrap_or(false);
    if !private {
        out.push("src/mcp/framing.rs: send_tool_text is gone or not private".into());
    }
    let mut callers: Vec<String> = files
        .iter()
        .flat_map(|f| {
            writes(f, "send_tool_text(")
                .into_iter()
                .map(move |c| format!("{}:{c}", f.path))
        })
        .collect();
    callers.sort();
    let expected = [
        "src/mcp/framing.rs:send_file_bytes",
        "src/mcp/framing.rs:send_tool_error",
        "src/mcp/framing.rs:send_tool_result",
    ];
    if callers != expected {
        out.push(format!(
            "send_tool_text is called by {callers:?}, not {expected:?}"
        ));
    }
    out
}

/// Every MCP answer leaves cleaned, but a file's bytes an agent asked for
/// (#1977).
#[test]
fn every_mcp_answer_leaves_through_the_cleaner() {
    let files = sources_in(&["src/mcp"]);
    let calls: usize = files
        .iter()
        .map(|f| writes(f, "send_tool_result(").len())
        .sum();
    assert!(
        files.len() >= 15 && calls >= 10,
        "premise: the scan found {} files and {calls} tool answers",
        files.len()
    );
    let faults = faults(&files, WRITES, CLEANING);
    assert!(
        faults.is_empty(),
        "an MCP answer can leave uncleaned (#1977):\n{}",
        faults.join("\n")
    );
}

/// A file's production half, as the scan reads it.
fn source(path: &str, src: &str) -> Source {
    let half = crate::guard_support::production_half(src);
    Source {
        path: path.into(),
        text: half.chars().collect(),
        code: crate::guard_support::code_only(&half).chars().collect(),
    }
}

/// The guard reads each way round it: a raw write it doesn't list, a
/// cleaner taken out, a listed write gone, a public builder.
#[test]
fn the_guard_reads_each_way_round_it() {
    const FRAMING: &str = "fn send_tool_result(w: W, t: &str) { send_tool_text(w, &answer::cleaned(t)) }\n\
        fn send_tool_error(w: W, t: &str) { send_tool_text(w, &answer::cleaned(t)) }\n\
        fn send_file_bytes(w: W, t: &str) { send_tool_text(w, t) }\n\
        fn send_tool_text(w: W, t: &str) { send_result(w, t) }\n";
    let listed: &[(&str, &str, &str, usize, &str)] = &[(
        "send_result(",
        "src/mcp/framing.rs",
        "send_tool_text",
        1,
        "",
    )];
    let cleaning: &[(&str, &str)] = &[("src/mcp/framing.rs", "send_tool_result")];
    let check = |files: &[Source]| faults(files, listed, cleaning);
    assert_eq!(
        check(&[source("src/mcp/framing.rs", FRAMING)]),
        Vec::<String>::new()
    );
    for (what, files, says) in [
        (
            "a raw write",
            vec![
                source("src/mcp/framing.rs", FRAMING),
                source(
                    "src/mcp/protocol.rs",
                    "fn list_scopes(w: W) { send_result(w, raw) }\n",
                ),
            ],
            "list_scopes writes send_result( 1 times",
        ),
        (
            "a cleaner taken out",
            vec![source(
                "src/mcp/framing.rs",
                &FRAMING.replacen("&answer::cleaned(t)", "t", 1),
            )],
            "send_tool_result doesn't clean",
        ),
        (
            "a listed write gone",
            vec![source(
                "src/mcp/framing.rs",
                &FRAMING.replace("send_result(w, t)", "w.write(t)"),
            )],
            "which is gone",
        ),
        (
            "a public builder",
            vec![source(
                "src/mcp/framing.rs",
                &FRAMING.replace("fn send_tool_text", "pub(super) fn send_tool_text"),
            )],
            "not private",
        ),
    ] {
        let found = check(&files);
        assert!(
            found.iter().any(|f| f.contains(says)),
            "{what} missed: {found:?}"
        );
    }
}
