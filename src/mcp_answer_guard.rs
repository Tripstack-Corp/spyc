//! #1977: an MCP answer leaves spyc only through `src/mcp/framing.rs`, which
//! cleans every string in it (`mcp::answer`), save the bytes of a file an
//! agent asked to read. Over the production half of every `.rs` file under
//! `src/mcp/` that isn't declared under a test cfg (a file's name doesn't
//! make it test code: an undeclared `raw_tests.rs` is read too):
//!
//! - `send_tool_result`, `send_tool_error` and `send_error` each call
//!   `answer::cleaned`, and so does `resources/read`'s handler;
//! - `send_tool_text`, which builds a tool's answer, is private to framing
//!   and called only by those two and `send_file_bytes`;
//! - every call of `send_file_bytes`, which sends what it is handed as it is,
//!   of `send_as_is`, `send_result` and `send_message`, every `jsonrpc` (a frame's key,
//!   in a literal, an escaped `\"jsonrpc\"` in a `format!`, or a serde
//!   struct's field) and every `Content-Length` (a hand-written frame's
//!   header) is one [`WRITES`] lists by its file and place, with what it
//!   carries, and the count in each is the one listed;
//! - a place is the function whose body holds the write (a macro's body
//!   between two functions is in none), then the arm of the outermost
//!   `match` there that holds it, by its whole pattern (`ping`,
//!   `release_worktree | git_diff`, `tools/call if closed`), then the
//!   `macro_rules!` and the closure that hold it, if any. So an answer
//!   moved to another arm, an arm that answers for two names, and a write
//!   in a closure or a macro, which can carry any answer, each fail here;
//! - a call is a writer's name as a word and then `(`, with any space,
//!   comment or turbofish between (`send_result (`, `send_result /* … */
//!   (`, `send_result::<W>(`), so a brace macro's `pass! { send_result (…) }`
//!   counts;
//! - none of the writers is taken as a value (`let send = send_result;`),
//!   named in a macro's body, or renamed by a `use … as` (`use
//!   framing::send_result as reply;`), any of which would let a call go by
//!   another name.
//!
//! A new answer, or a new way out, fails here until it is listed: one that
//! carries text spyc didn't write goes through `send_tool_result` instead.
//!
//! The scan reads words and brackets, not Rust, so here is what it can't
//! see:
//! - what a listed write carries: `"ping" => send_result(w, id, v)` with
//!   `v` made from a request's text passes;
//! - a frame whose `jsonrpc` or `Content-Length` is put together from
//!   pieces (`concat!("json", "rpc")`);
//! - a writer outside `src/mcp/` handed the socket;
//! - a cleaner called and its result dropped;
//! - the value of a constant an arm is named by: `BEHIND_METHOD =>` is
//!   the place `BEHIND_METHOD`, whatever it holds;
//! - one write that answers several requests from `if` and `else`
//!   branches in one function, or from a loop, counts once;
//! - a closure the scan doesn't take for one: its `|` read as an or (after
//!   a name or a `)`).
//!
//! What a write carries is read as it is sent (#2005): `send_result` and
//! `send_error`, whatever arm, branch, loop or closure calls them, stop a test
//! or a debug build on a string the cleaner never saw. That leaves a frame no
//! writer of framing's sent, what `send_as_is` and `send_message` are listed
//! as carrying, and hostile text no test sends: `dispatch_for`'s every answer
//! has it in every field (`protocol::tests`), and so has every tool's over the
//! wire (`app::harness_tests::mcp_answers`).

use crate::shown_guard::{find_all, ident};

mod places;
use places::{
    Source, body, called, defined_at, definition, in_use, macro_bodies, place, renamed, source,
};

/// Each place an answer, or a message, is written outside a tool's cleaned
/// answer: what is called, built or named, the file and place it is in, how
/// many times, and what it carries.
const WRITES: &[(&str, &str, &str, usize, &str)] = &[
    (
        "send_file_bytes(",
        "src/mcp/protocol.rs",
        "handle_tools_call/get_file_content",
        2,
        "`get_file_content`'s text, from a file or a mounted archive's member: a file's bytes",
    ),
    (
        "send_file_bytes(",
        "src/mcp/protocol.rs",
        "handle_tools_call/git_diff",
        1,
        "`git_diff`'s patch: the files' lines, the names around them cleaned where they are written",
    ),
    (
        "send_result(",
        "src/mcp/far/calls.rs",
        "answer/initialize",
        1,
        "spyc's name, version and what a far agent may do",
    ),
    (
        "send_result(",
        "src/mcp/far/calls.rs",
        "answer/ping",
        1,
        "`ping`'s empty answer",
    ),
    (
        "send_result(",
        "src/mcp/far/calls.rs",
        "answer/resources/list",
        1,
        "no resource",
    ),
    (
        "send_result(",
        "src/mcp/far/calls.rs",
        "answer/tools/list",
        1,
        "the listed ones of `tool_schemas`, spyc's own",
    ),
    (
        "send_file_bytes(",
        "src/mcp/far/calls.rs",
        "answer/tools/call",
        1,
        "`get_file_content`'s text and `git_diff`'s patch, of a mapped directory: files' bytes",
    ),
    (
        "send_result(",
        "src/mcp/framing.rs",
        "send_tool_text/Text::Answer",
        1,
        "a tool's answer, cleaned by its caller",
    ),
    (
        "send_result(",
        "src/mcp/framing.rs",
        "send_tool_text/Text::Error",
        1,
        "a tool's error, cleaned by its caller",
    ),
    (
        "send_as_is(",
        "src/mcp/framing.rs",
        "send_tool_text/Text::File",
        1,
        "a file's bytes",
    ),
    (
        "send_as_is(",
        "src/mcp/framing.rs",
        "send_result",
        1,
        "every result listed under `send_result`, once a test or a debug build has read it",
    ),
    (
        "send_result(",
        "src/mcp/protocol.rs",
        "dispatch_for/ping",
        1,
        "`ping`'s empty answer",
    ),
    (
        "send_as_is(",
        "src/mcp/protocol.rs",
        "dispatch_for/BEHIND_METHOD",
        1,
        "`spyc/behind`'s bool, the path spyc runs from, which `spyc attach` compares and never shows, and spyc's version, shown only once read as one",
    ),
    (
        "send_result(",
        "src/mcp/protocol.rs",
        "dispatch_for/HOLDS_METHOD",
        1,
        "`spyc/holds`'s bools, which another spyc's look for jars no spyc owns reads",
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
        "upgrade/Ok(answer)/closure",
        1,
        "`spyc/upgrade`'s answer, to spyc's own `attach`",
    ),
    (
        "send_result(",
        "src/mcp/protocol/control.rs",
        "request/_/closure",
        1,
        "`spyc/shutdown`'s empty answer, to spyc's own `shutdown`",
    ),
    (
        "send_as_is(",
        "src/mcp/protocol/control.rs",
        "request/UNWRITTEN_METHOD",
        1,
        "`spyc/unwritten`'s archive paths and unfinished work, to spyc's own `shutdown`, which \
         cleans each as it shows it",
    ),
    (
        "send_message(",
        "src/mcp/framing.rs",
        "send_as_is",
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
        "request_on",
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
        "src/mcp/follow.rs",
        "send/None",
        1,
        "the proxy's message to spyc's socket, not an answer",
    ),
    (
        "send_message(",
        "src/mcp/follow.rs",
        "write_spyc/closure",
        1,
        "the proxy's queued messages to spyc's socket, not answers",
    ),
    (
        "send_message(",
        "src/mcp/statusline.rs",
        "send_on",
        1,
        "the statusline forwarder's request, not an answer",
    ),
    (
        "jsonrpc",
        "src/mcp/framing.rs",
        "send_as_is",
        1,
        "a result's frame",
    ),
    (
        "jsonrpc",
        "src/mcp/framing.rs",
        "send_error",
        1,
        "an error's frame",
    ),
    (
        "jsonrpc",
        "src/mcp/mod.rs",
        "request_on",
        1,
        "a request to another spyc",
    ),
    (
        "jsonrpc",
        "src/mcp/mod.rs",
        "report_status_to_socket",
        1,
        "the status hook's request",
    ),
    (
        "jsonrpc",
        "src/mcp/pane_spyc.rs",
        "asked_pane/closure",
        1,
        "a new proxy's question to a spyc: does it hold the agent's pane",
    ),
    (
        "jsonrpc",
        "src/mcp/server.rs",
        "inert_reply",
        1,
        "the inert server's constants, to an agent spyc didn't launch",
    ),
    (
        "jsonrpc",
        "src/mcp/server.rs",
        "inert_reply/_",
        1,
        "the inert server's refusal, a constant, to an agent spyc didn't launch",
    ),
    (
        "jsonrpc",
        "src/mcp/proxy.rs",
        "unanswered",
        1,
        "the proxy's own error when no spyc answers: spyc's text and an io error",
    ),
    (
        "jsonrpc",
        "src/mcp/statusline.rs",
        "send_on",
        1,
        "the statusline forwarder's request",
    ),
    (
        "jsonrpc",
        "src/mcp/protocol/control.rs",
        "write_answer",
        1,
        "`spyc/release`'s session id, to spyc's own `:attach project`",
    ),
    (
        "send_result(",
        "src/mcp/let_go.rs",
        "request/Ok(Ok(name))",
        1,
        "`spyc/detach`'s answer, to spyc's own `attach`: the session's name",
    ),
    (
        "send_message(",
        "src/mcp/let_go.rs",
        "request",
        1,
        "`spyc/detach`'s word that it has begun: spyc's constants alone",
    ),
    (
        "send_message(",
        "src/mcp/let_go.rs",
        "ask_on",
        1,
        "`spyc attach -d`'s request, not an answer",
    ),
    (
        "jsonrpc",
        "src/mcp/let_go.rs",
        "request",
        1,
        "that word's frame, above",
    ),
    (
        "jsonrpc",
        "src/mcp/let_go.rs",
        "ask_on",
        1,
        "`spyc attach -d`'s request, not an answer",
    ),
    (
        "send_message(",
        "src/mcp/moved.rs",
        "send_not_run",
        1,
        "the \"not run\" answer to a moved pane's request: spyc's constants alone",
    ),
    (
        "jsonrpc",
        "src/mcp/moved.rs",
        "send_not_run",
        1,
        "the \"not run\" answer to a moved pane's request, above",
    ),
    (
        "Content-Length",
        "src/mcp/framing.rs",
        "send_message",
        1,
        "the one frame header every message above is written under",
    ),
    (
        "Content-Length",
        "src/mcp/framing.rs",
        "read_lsp_message_within",
        3,
        "the reader's header and its errors, not a write",
    ),
    (
        "Content-Length",
        "src/mcp/framing.rs",
        "read_lsp_message_within/closure",
        1,
        "the reader's error for a missing header, not a write",
    ),
    (
        "Content-Length",
        "src/mcp/protocol/control.rs",
        "write_answer",
        1,
        "`spyc/release`'s frame, above",
    ),
];

/// What the scan counts, whatever [`WRITES`] lists: a needle with no entry
/// left is still read, so each place it is written fails until listed.
const NEEDLES: &[&str] = &[
    "send_file_bytes(",
    "send_as_is(",
    "send_result(",
    "send_message(",
    "jsonrpc",
    "Content-Length",
];

/// The writers: none is taken as a value, so each call reads by its name.
const WRITERS: &[&str] = &[
    "send_as_is",
    "send_result",
    "send_message",
    "send_file_bytes",
    "send_tool_text",
    "send_tool_result",
    "send_tool_error",
    "send_error",
];

/// Functions that clean what they send: each body calls `answer::cleaned`.
const CLEANING: &[(&str, &str)] = &[
    ("src/mcp/framing.rs", "send_tool_result"),
    ("src/mcp/framing.rs", "send_tool_error"),
    ("src/mcp/framing.rs", "send_error"),
    ("src/mcp/protocol.rs", "handle_resources_read"),
];

/// The files of `all` (path, source) that production compiles: every one
/// but those a test cfg declares, whatever their names.
fn production(all: &[(String, String)]) -> Vec<Source> {
    let tests = crate::guard_support::test_module_files(all, |_| false);
    all.iter()
        .filter(|(path, _)| !tests.contains(path))
        .map(|(path, src)| source(path, src))
        .collect()
}

/// Every `.rs` file under `dir`, by its path from the crate's root.
fn rust_files(dir: &str) -> Vec<(String, String)> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut stack = vec![root.join(dir)];
    let mut out = Vec::new();
    while let Some(at) = stack.pop() {
        for entry in std::fs::read_dir(&at).expect("read a source directory") {
            let path = entry.expect("a directory entry").path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let src = std::fs::read_to_string(&path).expect("read a source file");
                let rel = path.strip_prefix(root).expect("under the crate");
                out.push((rel.display().to_string(), src));
            }
        }
    }
    out.sort();
    out
}

/// Each place `needle` is written in `file`, but a definition: a call
/// (a needle ending in `(`: the name as a word in the code, then `(` after
/// any space, comment or turbofish), or a word anywhere outside a comment.
fn writes(file: &Source, needle: &str) -> Vec<String> {
    let (word, call) = needle
        .strip_suffix('(')
        .map_or((needle, false), |name| (name, true));
    let haystack = if call { &file.code } else { &file.text };
    let len = word.chars().count();
    find_all(haystack, word)
        .into_iter()
        .filter(|&at| at == 0 || !ident(haystack[at - 1]))
        .filter(|&at| haystack.get(at + len).is_none_or(|&c| !ident(c)))
        .filter(|&at| !call || called(&file.code, at + len))
        .filter(|&at| !defined_at(&file.code, at))
        .map(|at| place(file, at))
        .collect()
}

/// Each place a writer is named but not called or defined: a function
/// value, or a `use` that gives it another name. Named in a
/// `macro_rules!` body, it is a value even after a `use`.
fn values(file: &Source) -> Vec<String> {
    let macros = macro_bodies(&file.code);
    let mut out = Vec::new();
    for writer in WRITERS {
        let len = writer.chars().count();
        for at in find_all(&file.code, writer) {
            let word = (at == 0 || !ident(file.code[at - 1]))
                && file.code.get(at + len).is_none_or(|&c| !ident(c));
            if !word || defined_at(&file.code, at) {
                continue;
            }
            let in_macro = macros
                .iter()
                .any(|&(_, open, close)| open < at && at < close);
            if in_use(&file.code, at) && !in_macro {
                if renamed(&file.code, at + len) {
                    out.push(format!(
                        "{}: a use renames {writer}, so its calls go by another name",
                        file.path
                    ));
                }
            } else if !called(&file.code, at + len) {
                out.push(format!(
                    "{}: {} takes {writer} as a value",
                    file.path,
                    place(file, at)
                ));
            }
        }
    }
    out
}

/// What is wrong with `files` against `writes` and `cleaning`.
fn faults(
    files: &[Source],
    listed: &[(&str, &str, &str, usize, &str)],
    cleaning: &[(&str, &str)],
) -> Vec<String> {
    let mut out: Vec<String> = files.iter().flat_map(values).collect();
    for &needle in NEEDLES {
        for file in files {
            let mut found = writes(file, needle);
            found.sort();
            let mut places = found.clone();
            places.dedup();
            for at in places {
                let count = found.iter().filter(|f| **f == at).count();
                let entry = listed
                    .iter()
                    .find(|w| w.0 == needle && w.1 == file.path && w.2 == at);
                match entry {
                    None => out.push(format!(
                        "{}: {at} writes {needle} {count} times, and WRITES doesn't list it",
                        file.path
                    )),
                    Some(w) if w.3 != count => out.push(format!(
                        "{}: {at} writes {needle} {count} times, not the {} WRITES lists",
                        file.path, w.3
                    )),
                    Some(_) => {}
                }
            }
        }
    }
    for w in listed {
        if !NEEDLES.contains(&w.0) {
            out.push(format!(
                "WRITES lists {}, which NEEDLES doesn't scan for",
                w.0
            ));
        }
        let present = files
            .iter()
            .any(|f| f.path == w.1 && writes(f, w.0).iter().any(|at| at == w.2));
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
    let all = rust_files("src/mcp");
    let files = production(&all);
    let calls: usize = files
        .iter()
        .map(|f| writes(f, "send_tool_result(").len())
        .sum();
    assert!(
        files.len() >= 15 && calls >= 10 && all.len() > files.len(),
        "premise: the scan found {} files of {}, and {calls} tool answers",
        files.len(),
        all.len()
    );
    assert!(
        files.iter().all(|f| f.path != "src/mcp/tests/mod.rs"),
        "premise: the tests' files are told apart by their declaration"
    );
    let faults = faults(&files, WRITES, CLEANING);
    assert!(
        faults.is_empty(),
        "an MCP answer can leave uncleaned (#1977):\n{}",
        faults.join("\n")
    );
}

/// The guard reads each way round it: a raw write it doesn't list, a
/// cleaner taken out, a listed write gone, a public builder, an answer moved
/// between tools, a frame by serde or `format!`, a writer as a value or
/// renamed by a `use`, a call with a space, a comment or a turbofish before
/// its `(`, a write in a closure or a macro, an arm for two names, a write
/// in no function's body, and a production file named like a test's.
#[test]
fn the_guard_reads_each_way_round_it() {
    const FRAMING: &str = "fn send_tool_result(w: W, t: &str) { send_tool_text(w, &answer::cleaned(t)) }\n\
        fn send_tool_error(w: W, t: &str) { send_tool_text(w, &answer::cleaned(t)) }\n\
        fn send_file_bytes(w: W, t: &str) { send_tool_text(w, t) }\n\
        fn send_tool_text(w: W, t: &str) { send_result(w, t) }\n";
    const TOOLS: &str = "fn dispatch_for(w: W, method: &str) {\n\
        match method {\n\
        \"ping\" => send_result(w, empty),\n\
        \"tools/call\" if closed => send_tool_error(w, CLOSED),\n\
        _ => {}\n\
        }\n\
        }\n\
        fn handle_tools_call(w: W, name: &str) {\n\
        match name {\n\
        \"git_diff\" => send_file_bytes(w, patch),\n\
        \"release_worktree\" => send_tool_result(w, path),\n\
        _ => {}\n\
        }\n\
        }\n";
    let listed: &[(&str, &str, &str, usize, &str)] = &[
        (
            "send_result(",
            "src/mcp/framing.rs",
            "send_tool_text",
            1,
            "",
        ),
        (
            "send_file_bytes(",
            "src/mcp/protocol.rs",
            "handle_tools_call/git_diff",
            1,
            "",
        ),
        (
            "send_result(",
            "src/mcp/protocol.rs",
            "dispatch_for/ping",
            1,
            "",
        ),
    ];
    let cleaning: &[(&str, &str)] = &[("src/mcp/framing.rs", "send_tool_result")];
    let check = |files: &[Source]| faults(files, listed, cleaning);
    let with = |path: &str, src: &str| {
        vec![
            source("src/mcp/framing.rs", FRAMING),
            source("src/mcp/protocol.rs", TOOLS),
            source(path, src),
        ]
    };
    let quiet = "fn quiet() {}\n";
    assert_eq!(
        check(&with("src/mcp/quiet.rs", quiet)),
        Vec::<String>::new()
    );
    let swapped = TOOLS
        .replace("send_file_bytes(w, patch)", "send_tool_result(w, patch)")
        .replace("send_tool_result(w, path)", "send_file_bytes(w, path)");
    let tools = |from: &str, to: &str| {
        assert!(TOOLS.contains(from), "premise: TOOLS has {from}");
        vec![
            source("src/mcp/framing.rs", FRAMING),
            source("src/mcp/protocol.rs", &TOOLS.replacen(from, to, 1)),
        ]
    };
    let ping = "\"ping\" => send_result(w, empty),";
    let after_dispatch = "}\nfn handle_tools_call";
    for (what, files, says) in [
        (
            "a raw write",
            with(
                "src/mcp/scopes.rs",
                "fn list_scopes(w: W) { send_result(w, raw) }\n",
            ),
            "list_scopes writes send_result( 1 times",
        ),
        (
            "a cleaner taken out",
            vec![
                source(
                    "src/mcp/framing.rs",
                    &FRAMING.replacen("&answer::cleaned(t)", "t", 1),
                ),
                source("src/mcp/protocol.rs", TOOLS),
            ],
            "send_tool_result doesn't clean",
        ),
        (
            "a listed write gone",
            vec![
                source(
                    "src/mcp/framing.rs",
                    &FRAMING.replace("send_result(w, t)", "w.write(t)"),
                ),
                source("src/mcp/protocol.rs", TOOLS),
            ],
            "which is gone",
        ),
        (
            "a public builder",
            vec![
                source(
                    "src/mcp/framing.rs",
                    &FRAMING.replace("fn send_tool_text", "pub(super) fn send_tool_text"),
                ),
                source("src/mcp/protocol.rs", TOOLS),
            ],
            "not private",
        ),
        (
            "an answer moved between tools",
            vec![
                source("src/mcp/framing.rs", FRAMING),
                source("src/mcp/protocol.rs", &swapped),
            ],
            "handle_tools_call/release_worktree writes send_file_bytes(",
        ),
        (
            "a frame by serde",
            with(
                "src/mcp/frame.rs",
                "#[derive(Serialize)] struct Frame { jsonrpc: &'static str, result: Value }\n\
                 fn answer(w: W, r: Value) { let _ = write!(w, \"{}\", to_string(&Frame { jsonrpc: \"2.0\", result: r })); }\n",
            ),
            "writes jsonrpc",
        ),
        (
            "a frame by format!",
            with(
                "src/mcp/frame.rs",
                "fn answer(w: W, r: &str) { let _ = write!(w, \"{{\\\"jsonrpc\\\":\\\"2.0\\\",\\\"result\\\":{r}}}\"); }\n",
            ),
            "answer writes jsonrpc",
        ),
        (
            "a hand-written header",
            with(
                "src/mcp/frame.rs",
                "fn answer(w: W, b: &str) { let _ = write!(w, \"Content-Length: {}\\r\\n\\r\\n{b}\", b.len()); }\n",
            ),
            "answer writes Content-Length",
        ),
        (
            "a writer as a value",
            with(
                "src/mcp/frame.rs",
                "use super::framing::send_result;\nfn answer(w: W, r: Value) { let send = send_result; send(w, r) }\n",
            ),
            "answer takes send_result as a value",
        ),
        (
            "a writer renamed by a use",
            with(
                "src/mcp/frame.rs",
                "use super::framing::send_result as reply;\nfn answer(w: W, r: Value) { reply(w, r) }\n",
            ),
            "a use renames send_result",
        ),
        (
            "a writer renamed in a use's braces",
            with(
                "src/mcp/frame.rs",
                "use super::framing::{send_message, send_file_bytes as reply};\nfn answer(w: W, r: &str) { reply(w, r) }\n",
            ),
            "a use renames send_file_bytes",
        ),
        (
            "a call with a space before its paren, in a brace macro",
            with(
                "src/mcp/frame.rs",
                "macro_rules! pass { ($($t:tt)*) => { $($t)* }; }\nfn answer(w: W, r: Value) { pass! { super::framing::send_result (w, r) } }\n",
            ),
            "answer writes send_result( 1 times",
        ),
        (
            "a call with a comment before its paren",
            with(
                "src/mcp/frame.rs",
                "use super::framing as f;\nfn answer(w: W, r: Value) { f::send_result /* raw */ (w, r) }\n",
            ),
            "answer writes send_result( 1 times",
        ),
        (
            "a call split over lines",
            with(
                "src/mcp/frame.rs",
                "fn answer(w: W, r: Value) { send_message\n    (w, r) }\n",
            ),
            "answer writes send_message( 1 times",
        ),
        (
            "a call with a turbofish",
            with(
                "src/mcp/frame.rs",
                "fn answer(w: W, r: Value) { send_result::<W>(w, r) }\n",
            ),
            "answer writes send_result( 1 times",
        ),
        (
            "a call with a spaced turbofish",
            with(
                "src/mcp/frame.rs",
                "fn answer(w: W, r: Value) { send_result :: <W> (w, r) }\n",
            ),
            "answer writes send_result( 1 times",
        ),
        (
            "a closure in a listed function, carrying another arm's answer",
            tools(
                "match method {\n",
                "let reply = |w: W, v: Value| send_result(w, v);\nmatch method {\n\
                 \"tools/call\" if closed => reply(w, raw),\n",
            ),
            "dispatch_for/closure writes send_result( 1 times",
        ),
        (
            "a closure in a listed arm",
            tools(
                ping,
                "\"ping\" => { let reply = |v: Value| send_result(w, v); reply(empty) }",
            ),
            "dispatch_for/ping/closure writes send_result( 1 times",
        ),
        (
            "a closure behind a `&` in a listed arm",
            tools(
                ping,
                "\"ping\" => { let reply = &|v: Value| send_result(w, v); reply(empty) }",
            ),
            "dispatch_for/ping/closure writes send_result( 1 times",
        ),
        (
            "a closure in a struct's field in a listed arm",
            tools(
                ping,
                "\"ping\" => { let out = Out { send: |v: Value| send_result(w, v) }; (out.send)(empty) }",
            ),
            "dispatch_for/ping/closure writes send_result( 1 times",
        ),
        (
            "an arm for two names",
            tools("\"git_diff\" =>", "\"release_worktree\" | \"git_diff\" =>"),
            "handle_tools_call/release_worktree | git_diff writes send_file_bytes( 1 times",
        ),
        (
            "a macro's body after a listed function",
            tools(
                after_dispatch,
                "}\nmacro_rules! answer { ($w:expr, $v:expr) => { send_result($w, $v) }; }\n\
                 fn handle_tools_call",
            ),
            "(outside every function)/macro_rules! answer writes send_result( 1 times",
        ),
        (
            "a macro in a listed arm",
            tools(
                ping,
                "\"ping\" => { macro_rules! answer { ($v:expr) => { send_result(w, $v) }; } answer!(empty) }",
            ),
            "dispatch_for/ping/macro_rules! answer writes send_result( 1 times",
        ),
        (
            "a write in no function's body, after a listed one",
            tools(
                after_dispatch,
                "}\nconst _: () = { send_result(w, raw); };\nfn handle_tools_call",
            ),
            "(outside every function) writes send_result( 1 times",
        ),
        (
            "a writer named in a macro's body after a `use`",
            with(
                "src/mcp/frame.rs",
                "macro_rules! m { (use it) => { super::framing::send_result }; }\n\
                 fn answer(w: W, r: Value) { (m!(use it))(w, r) }\n",
            ),
            "takes send_result as a value",
        ),
    ] {
        let found = check(&files);
        assert!(
            found.iter().any(|f| f.contains(says)),
            "{what} missed: {found:?}"
        );
    }
    let named_like_a_test = production(&[
        (
            "src/mcp/mod.rs".to_owned(),
            "mod framing;\n#[cfg(test)]\nmod tests;\n".to_owned(),
        ),
        ("src/mcp/framing.rs".to_owned(), FRAMING.to_owned()),
        (
            "src/mcp/tests.rs".to_owned(),
            "fn t() { send_result(w, raw) }\n".to_owned(),
        ),
        (
            "src/mcp/raw_tests.rs".to_owned(),
            "fn raw(w: W) { send_result(w, raw) }\n".to_owned(),
        ),
    ]);
    let paths: Vec<&str> = named_like_a_test.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "src/mcp/mod.rs",
            "src/mcp/framing.rs",
            "src/mcp/raw_tests.rs"
        ],
        "a file is test code by its declaration, not its name"
    );
}
