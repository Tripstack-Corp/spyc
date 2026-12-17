//! Which session files the prune spares (H8 of the 3.0 review, #1848).

use super::{ProcessExact, manifest};

/// Whether the session file at `path` is spared: saved on another process
/// table (#1848), or by a spyc that still runs. Its `pid`, `process_started`,
/// exact start (#1708) and process table are read on their own, so a file in
/// a form this build can't read whole is spared too while its spyc runs. An
/// older spyc's file, which doesn't say where it was saved, is judged by its
/// pid, as it always was.
pub fn kept_from_the_prune(path: &std::path::Path) -> bool {
    use crate::proc_group::table::{self, Table, Whereabouts};
    let Some(json) = crate::state::private::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
    else {
        return false;
    };
    let saved = serde_json::from_value::<Table>(json.clone()).unwrap_or_default();
    match saved
        .recorded()
        .then(|| table::judge(&saved, &table::here()))
    {
        Some(Whereabouts::EarlierBoot) => return false,
        Some(Whereabouts::Elsewhere) => return true,
        Some(Whereabouts::Here) | None => {}
    }
    let pid = json
        .get("pid")
        .and_then(serde_json::Value::as_u64)
        .and_then(|p| u32::try_from(p).ok());
    let started = json
        .get("process_started")
        .and_then(serde_json::Value::as_u64);
    let exact = serde_json::from_value::<ProcessExact>(json).unwrap_or_default();
    manifest::another_spyc_runs(pid, started, exact.into())
}
