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
