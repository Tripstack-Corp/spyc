//! #1708's tests: a saved process's exact identity, as the kernel keeps it,
//! tells it from a later process with its pid where seconds can't.

use crate::pane::jar::{JarProcess, runs};

/// The exact identity of live process `pid` as a record's fields, read
/// here from the system directly, its start moved by `bump` (in ticks on
/// Linux, microseconds on macOS): a later process within the same second.
pub(crate) fn exact_fields(pid: u32, bump: u64) -> serde_json::Map<String, serde_json::Value> {
    let mut fields = serde_json::Map::new();
    #[cfg(target_os = "linux")]
    {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).expect("its stat reads");
        let rest = &stat[stat.rfind(')').expect("a comm") + 1..];
        let ticks: u64 = rest
            .split_whitespace()
            .nth(19)
            .and_then(|t| t.parse().ok())
            .expect("its starttime");
        let id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").expect("a boot id");
        fields.insert("boot_id".into(), id.trim().into());
        fields.insert("start_ticks".into(), (ticks + bump).into());
    }
    #[cfg(target_os = "macos")]
    {
        let info = libproc::proc_pid::pidinfo::<libproc::bsd_info::BSDInfo>(
            i32::try_from(pid).expect("a pid"),
            0,
        )
        .expect("its start reads");
        let us = info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec;
        fields.insert("start_us".into(), (us + bump).into());
    }
    fields
}

/// A jar record for live process `pid`, its seconds as they read now and
/// its exact fields as given.
fn record(pid: u32, exact: serde_json::Map<String, serde_json::Value>) -> JarProcess {
    let started = crate::proc_group::started_epoch_secs(pid).expect("premise: its start reads");
    let mut json = serde_json::Map::new();
    json.insert("pid".into(), pid.into());
    json.insert("started".into(), started.into());
    json.extend(exact);
    serde_json::from_value(json.into()).expect("a jar record")
}

/// #1708: a process that took a saved one's pid within the same second
/// reads as that process by seconds and slack; its exact start tells them
/// apart, so it is no jar of the record's, and the record's own is.
#[test]
fn a_pid_reused_within_the_slack_is_no_saved_process() {
    let me = std::process::id();
    assert!(
        runs(record(me, exact_fields(me, 0))),
        "the saved process itself"
    );
    assert!(
        !runs(record(me, exact_fields(me, 1))),
        "a process with another exact start, within the slack, read as the saved one"
    );
}

/// #1708: a record from another boot names no process of this one, though
/// a process here has its pid and its seconds.
#[cfg(target_os = "linux")]
#[test]
fn a_record_from_another_boot_names_no_process() {
    let me = std::process::id();
    let mut exact = exact_fields(me, 0);
    exact.insert(
        "boot_id".into(),
        "00000000-0000-4000-8000-000000000000".into(),
    );
    assert!(
        !runs(record(me, exact)),
        "a record of another boot read as this boot's process"
    );
}

/// #1708: a record without the exact fields, as 3.0 writes it, is judged
/// by its seconds and slack, as before.
#[test]
fn a_record_without_exact_fields_is_judged_by_its_seconds() {
    let me = std::process::id();
    let live = record(me, serde_json::Map::new());
    assert!(runs(live), "an older record of a live jar");
    let later = JarProcess {
        started: live.started + crate::proc_group::START_SLACK_SECS + 1,
        ..live
    };
    assert!(!runs(later), "an older record of another process");
}
