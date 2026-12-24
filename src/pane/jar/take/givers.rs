//! The spycs this one took a session from (`took_over_from`), whose jars a
//! take-back waits for rather than read as another spyc's.

use super::gone_here;

/// The spycs this one took a session from: by a `^d`'s handover or a
/// `:detach`, at the start, and by each `:attach`.
static TOOK_OVER_FROM: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());

/// Say this spyc took a session from the spyc `pid`, whose jars it waits
/// for as that spyc lets them go.
pub fn took_over_from(pid: u32) {
    let mut from = TOOK_OVER_FROM
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !from.contains(&pid) {
        from.push(pid);
    }
}

/// Whether this spyc took a session from the spyc `pid`.
pub(super) fn took_over_from_pid(pid: u32) -> bool {
    TOOK_OVER_FROM
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains(&pid)
}

/// Whether a spyc this one took a session from still runs, which a jar may
/// name as its owner yet. An `:upgrade`'s image isn't told of it, and would
/// read such a jar as another spyc's; one that has gone it knows for gone
/// ([`Holder::Gone`](super::Holder::Gone)).
pub fn a_giver_runs() -> bool {
    TOOK_OVER_FROM
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .any(|&pid| !gone_here(pid))
}
