//! The sessions a spyc under test has saved, as spyc reads them: shared by
//! the integration tests that read a session's file.
#![allow(
    dead_code,
    reason = "each test crate that includes this file uses only part of it"
)]

use std::path::{Path, PathBuf};

/// The saved sessions in the state directory `state`: the `.json` files of
/// `spyc/sessions`, as spyc's `load_manifests` reads them. A save's
/// temporary (`write_atomic`'s `.tmp…`) isn't a saved session yet: read, it
/// can be partial, and a listing that names it can miss the file it is
/// renamed to (#1591).
pub fn saved_session_files(state: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(state.join("spyc").join("sessions"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect()
}

/// The `jar_socket` a saved session in `state` records, once one does.
pub fn saved_jar_socket(state: &Path) -> Option<PathBuf> {
    saved_session_files(state)
        .into_iter()
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .find_map(|text| {
            let at = text.find("\"jar_socket\"")?;
            let rest = &text[at + "\"jar_socket\"".len()..];
            let start = rest.find('"')? + 1;
            let end = start + rest[start..].find('"')?;
            Some(PathBuf::from(&rest[start..end]))
        })
}

/// The `pid` each session file in `state` names, `None` for one saved as no
/// running spyc's.
pub fn saved_pids(state: &Path) -> Vec<Option<i64>> {
    saved_session_files(state)
        .into_iter()
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .filter_map(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .map(|v| v["pid"].as_i64())
        .collect()
}

/// The name each session file in `state` gives.
pub fn saved_names(state: &Path) -> Vec<String> {
    saved_session_files(state)
        .into_iter()
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .filter_map(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .filter_map(|v| v["name"].as_str().map(str::to_string))
        .collect()
}

/// Every `jar_socket` the session files in `state` record.
pub fn saved_jar_sockets(state: &Path) -> Vec<String> {
    fn collect(v: &serde_json::Value, found: &mut Vec<String>) {
        match v {
            serde_json::Value::Object(o) => {
                if let Some(s) = o.get("jar_socket").and_then(|s| s.as_str()) {
                    found.push(s.to_string());
                }
                o.values().for_each(|v| collect(v, found));
            }
            serde_json::Value::Array(a) => a.iter().for_each(|v| collect(v, found)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    for text in saved_session_files(state)
        .into_iter()
        .filter_map(|path| std::fs::read_to_string(path).ok())
    {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
            collect(&v, &mut found);
        }
    }
    found.sort();
    found.dedup();
    found
}
