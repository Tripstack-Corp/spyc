//! Guard: nothing of a real person, machine or account is in the recorded
//! Claude Code sessions, `tests/fixtures/claude@<version>/`, which are public.
//! `scripts/record-claude-fixtures` cleans what it records and stops at a
//! field it doesn't know. This looks at the files themselves for the shapes of
//! what must not be there, however they came to be.
//!
//! What a fixture may have instead: ids counted up from 1, the folder
//! `/home/user/demo` and times of 2026-01-01.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

/// The most every recorded version may take together.
const MOST_BYTES: u64 = 300 * 1024;

/// What a made-up value looks like: taken out before the shapes are looked for.
static MADE_UP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?x) 00000000-0000-4000-8000-[0-9]{12}
        | \b(?:toolu|msg)_[0-9]{6}\b
        | \ba[0-9]{16}\b
        | \bid-[0-9]{6}\b
        | 2026-01-01T12:[0-9]{2}:[0-9]{2}\.000Z
        | /home/user\b",
    )
    .expect("a valid pattern")
});

/// What must not be there: what it is, and its shape.
static SHAPES: LazyLock<Vec<(&str, Regex)>> = LazyLock::new(|| {
    [
        (
            "a token",
            r"\bsk-|\bgh[a-z]_|\bgithub_pat_|\bAKIA|\bxox[a-z]-|\beyJ|(?i:bearer )|\bAIza|-----BEGIN",
        ),
        ("an address", r"[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+\.[A-Za-z]"),
        (
            "a path of a real machine",
            r"/Users/|/home/|/root/|/private/|/var/folders/|\b[A-Z]:\\",
        ),
        ("a host's name", r"\b[A-Za-z0-9-]+\.(?:local|lan|internal)\b"),
        ("an IP address", r"\b[0-9]{1,3}(?:\.[0-9]{1,3}){3}\b"),
        ("a git remote", r"\bgit@|\.git\b|\bssh://|https?://"),
        (
            "an id that isn't made up",
            r"(?i)[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}|\b(?:toolu|msg|req|org|user|session)_[A-Za-z0-9]*[0-9]|\b[0-9a-f]{16,}\b",
        ),
        ("a time that isn't made up", r"\b(?:19|20)[0-9]{2}-[0-9]{2}-[0-9]{2}|\b1[0-9]{12}\b"),
        ("long base64", r"[A-Za-z0-9+/=]{40,}"),
    ]
    .into_iter()
    .map(|(what, shape)| (what, Regex::new(shape).expect("a valid pattern")))
    .collect()
});

/// The first thing in `line` that must not be there: in the line as it is
/// written, in a key or a string of it as it reads, or over two strings one after
/// the other.
fn found(line: &str) -> Option<String> {
    let (mut keys, mut strings) = (Vec::new(), Vec::new());
    if let Ok(record) = serde_json::from_str(line) {
        read_strings(&record, &mut keys, &mut strings);
    }
    for text in keys.iter_mut().chain(&mut strings) {
        *text = MADE_UP.replace_all(text, "~").into_owned();
    }
    let first = |text: &str, over: Option<usize>| {
        SHAPES.iter().find_map(|(what, shape)| {
            let hit = shape
                .find_iter(text)
                .find(|hit| over.is_none_or(|at| hit.start() < at && at < hit.end()))?;
            Some(format!("{what}: {:?}", hit.as_str()))
        })
    };
    first(&MADE_UP.replace_all(line, "~"), None)
        .or_else(|| {
            let read = keys.iter().chain(&strings);
            read.into_iter().find_map(|text| first(text, None))
        })
        .or_else(|| {
            strings.windows(2).find_map(|two| {
                let joined = format!("{}{}", two[0], two[1]);
                first(&joined, Some(two[0].len()))
            })
        })
}

/// Every key and every string of `value` as they read, and those of the JSON a
/// string holds.
fn read_strings(value: &serde_json::Value, keys: &mut Vec<String>, strings: &mut Vec<String>) {
    use serde_json::Value;
    match value {
        Value::String(text) => {
            strings.push(text.clone());
            if text.starts_with(['{', '['])
                && let Ok(inner) = serde_json::from_str(text)
            {
                read_strings(&inner, keys, strings);
            }
        }
        Value::Array(values) => {
            for value in values {
                read_strings(value, keys, strings);
            }
        }
        Value::Object(fields) => {
            for (key, value) in fields {
                keys.push(key.clone());
                read_strings(value, keys, strings);
            }
        }
        _ => {}
    }
}

/// Every file of every recorded version.
fn fixtures(root: &Path) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = std::fs::read_dir(root)
        .unwrap_or_else(|e| panic!("{}: {e}", root.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_dir() && path.to_string_lossy().contains("/claude@"))
        .collect();
    let mut files = Vec::new();
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                files.push(path);
            }
        }
    }
    files
}

#[test]
fn recorded_sessions_name_no_one() {
    let files = fixtures(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures"));
    assert!(!files.is_empty(), "no recorded session to look at");
    let mut wrong = Vec::new();
    let mut bytes = 0;
    for file in &files {
        let name = file.display();
        let is_json = |file: &Path| {
            let ending = file.extension().and_then(|e| e.to_str());
            matches!(ending, Some("json" | "jsonl"))
        };
        if !is_json(file) {
            wrong.push(format!("{name}: not a file the recorder writes"));
        }
        let text = std::fs::read_to_string(file).unwrap_or_else(|e| panic!("{name}: {e}"));
        bytes += text.len() as u64;
        for (n, line) in text.lines().enumerate() {
            if let Some(what) = found(line) {
                wrong.push(format!("{name}:{}: {what}", n + 1));
            }
        }
        if let Some(what) = found(
            &name
                .to_string()
                .rsplit("tests/fixtures")
                .next()
                .unwrap()
                .replace("claude@", ""),
        ) {
            wrong.push(format!("{name}: its name has {what}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert!(bytes <= MOST_BYTES, "{bytes} bytes, over {MOST_BYTES}");
}

/// Each shape is one the guard sees, and what the recorder makes up isn't.
#[test]
fn the_guard_sees_what_must_not_be_there() {
    for (what, text) in [
        ("a token", "sk-ant-oat01-x"),
        ("a token", "ghp_abc"),
        ("a token", "eyJhbGciOi"),
        ("a token", "Authorization: Bearer x"),
        ("an address", "someone.else@example.com"),
        ("a path of a real machine", "/Users/someone/src"),
        ("a path of a real machine", "/home/someone/src"),
        ("a path of a real machine", "/home/username"),
        ("a path of a real machine", "/private/tmp/claude-501"),
        ("a host's name", "someones-mac.local"),
        ("an IP address", "10.0.0.17"),
        ("a git remote", "https://example.com/some/repository"),
        (
            "an id that isn't made up",
            "eaa724c8-2e5d-4463-bb05-06f4aea676da",
        ),
        (
            "an id that isn't made up",
            "00000000-0000-4000-8000-06f4aea676da",
        ),
        ("an id that isn't made up", "toolu_01AbCdEf"),
        ("an id that isn't made up", "msg_0123456789"),
        ("an id that isn't made up", "a0085869318e2269c"),
        ("an id that isn't made up", "req_011CS"),
        ("a time that isn't made up", "2026-12-27T00:58:12.745Z"),
        ("a time that isn't made up", "1798333212465"),
        (
            "long base64",
            "QmFzZSA2NCBvZiBzb21ldGhpbmcgdGhhdCBpcyBsb25nIGVub3VnaA==",
        ),
    ] {
        let seen = found(&format!(r#"{{"key":"{text}"}}"#));
        assert!(
            seen.as_ref().is_some_and(|seen| seen.starts_with(what)),
            "{text}: {seen:?}, not {what}"
        );
    }
    // Written with an escape, inside JSON in a string, as a key, or over two
    // fields one after the other.
    for (what, line) in [
        ("a token", r#"{"key":"a\nsk-ant-oat01-x"}"#),
        ("a token", r#"{"key":"a\tghp_abc"}"#),
        ("a token", r#"{"key":["a\u0020",{"b":"\u0073k-ant-x"}]}"#),
        ("a token", r#"{"a\nsk-ant-x":1}"#),
        ("a token", r#"{"key":"{\"in\":\"a\\nsk-ant-x\"}"}"#),
        ("a token", r#"{"first":"sk","second":"-ant-oat01-x"}"#),
        ("an address", r#"{"key":"someone\u0040example.com"}"#),
        ("an address", r#"{"user":"someone@","host":"example.com"}"#),
        ("a path of a real machine", r#"{"key":"\/Users\/someone"}"#),
        ("a path of a real machine", r#"{"key":"C:\\src"}"#),
        (
            "a path of a real machine",
            r#"{"key":"{\"in\":\"\\/Users\\/someone\"}"}"#,
        ),
        (
            "long base64",
            r#"["QmFzZSA2NCBvZiBzb21ldGhpbmcg","dGhhdCBpcyBsb25nIGVub3VnaA=="]"#,
        ),
    ] {
        let seen = found(line);
        assert!(
            seen.as_ref().is_some_and(|seen| seen.starts_with(what)),
            "{line}: {seen:?}, not {what}"
        );
    }
    let made_up = r#"{"uuid":"00000000-0000-4000-8000-000000000012","id":"toolu_000017",
        "message":"msg_000003","agentId":"a0000000000000021","task":"id-000020",
        "at":"2026-01-01T12:01:39.000Z","version":"2.1.352","cwd":"/home/user/demo",
        "file":"/home/user/.claude/projects/-home-user-demo/00000000-0000-4000-8000-000000000001.jsonl",
        "model":"claude-haiku-5-5","totalAPIDurationWithoutRetries":0}"#;
    assert_eq!(found(made_up), None);
}

/// With no recorded session there is nothing to look at, which is a failure
/// of its own (`recorded_sessions_name_no_one`), not a pass.
#[test]
fn a_folder_with_no_recording_has_no_files_to_pass() {
    let empty = tempfile::tempdir().unwrap();
    std::fs::create_dir(empty.path().join("codex-output")).unwrap();
    assert_eq!(fixtures(empty.path()), Vec::<PathBuf>::new());
}
