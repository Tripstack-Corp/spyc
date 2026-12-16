//! #1708's tests: a saved process's exact identity, as the kernel keeps it,
//! tells it from a later process with its pid where seconds can't.

use crate::pane::jar::{JarProcess, runs};

/// The exact identity of live process `pid` as a record's fields, read
/// here from the system directly, its start moved by `bump` (in ticks on
/// Linux, microseconds on macOS): a later process within the same second.
pub fn exact_fields(pid: u32, bump: u64) -> serde_json::Map<String, serde_json::Value> {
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
pub fn record(pid: u32, exact: serde_json::Map<String, serde_json::Value>) -> JarProcess {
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

/// #1708, the rule: where the record and the read both carry an exact
/// start, it decides, whatever the seconds say; a boot that differs is a
/// process gone, even one whose start can't be read; with none to compare,
/// the seconds decide as before.
#[test]
fn an_exact_start_decides_over_the_seconds() {
    use crate::proc_group::{Exact, Read, START_SLACK_SECS, Saved, Signalable::Yes, Start};
    use crate::proc_group::{judge, judge_exactly};
    let boot = Some(uuid::Uuid::from_u128(1));
    let linux = |ticks| Exact {
        boot_id: boot,
        start_ticks: Some(ticks),
        start_us: None,
    };
    let mac = |us| Exact {
        start_us: Some(us),
        ..Exact::NONE
    };
    let read = |start, exact| Read { start, exact };
    let at = Start::At(1_000);
    for (saved, now) in [(linux(7), linux(7)), (mac(5), mac(5))] {
        assert_eq!(
            judge_exactly(Yes, read(at, now), 1_000 + 60, saved),
            Saved::Ours
        );
        assert_eq!(
            judge_exactly(Yes, read(Start::Unreadable, now), 1, saved),
            Saved::Ours
        );
    }
    for (saved, now) in [(linux(7), linux(8)), (mac(5), mac(6))] {
        assert_eq!(
            judge_exactly(Yes, read(at, now), 1_001, saved),
            Saved::Gone,
            "a later process within the slack"
        );
    }
    let other = Exact {
        boot_id: Some(uuid::Uuid::from_u128(2)),
        ..Exact::NONE
    };
    assert_eq!(
        judge_exactly(Yes, read(at, other), 1_000, linux(7)),
        Saved::Gone
    );
    assert_eq!(
        judge_exactly(Yes, read(Start::Unreadable, other), 1_000, linux(7)),
        Saved::Gone,
        "a record of another boot, its pid's start unread here"
    );
    for start in [
        at,
        Start::At(1_000 + START_SLACK_SECS + 1),
        Start::Unreadable,
        Start::Gone,
    ] {
        for (saved, now) in [
            (Exact::NONE, linux(7)),
            (linux(7), Exact::NONE),
            (mac(5), linux(7)),
        ] {
            assert_eq!(
                judge_exactly(Yes, read(start, now), 1_000, saved),
                judge(Yes, start, 1_000),
                "no exact start shared: the seconds decide"
            );
        }
    }
}

/// #1708: a process's exact start is what the kernel keeps, so neither a
/// clock step nor a boot start that can't be kept changes it, and a live
/// jar recorded with it is the one saved, never unconfirmed.
#[test]
fn a_clock_step_or_no_kept_boot_moves_no_exact_start() {
    use crate::proc_group::{CLOCK_STEP, KEEP_FAILS, Saved, read_of, saved_exactly};
    let me = std::process::id();
    let jar = crate::pane::jar::process_of(me).expect("premise: this process's start reads");
    assert!(!jar.exact.is_unread(), "premise: an exact start is read");
    CLOCK_STEP.set(30_143);
    let stepped = read_of(me).exact;
    CLOCK_STEP.set(0);
    KEEP_FAILS.set(true);
    let unkept = (read_of(me).exact, saved_exactly(me, jar.started, jar.exact));
    KEEP_FAILS.set(false);
    assert_eq!(stepped, jar.exact, "a clock step moved an exact start");
    assert_eq!(unkept, (jar.exact, Saved::Ours), "no kept boot start");
}

/// #1708, both directions: a record with the exact fields loads into 3.0's
/// shapes with its seconds intact, and 3.0's record loads here without
/// them; the fields are flat, named for their units, and the manifest's
/// version is unchanged.
#[test]
fn records_with_and_without_exact_fields_load_both_ways() {
    #[derive(serde::Deserialize)]
    struct JarProcess30 {
        pid: u32,
        started: u64,
    }
    #[derive(serde::Deserialize)]
    struct Manifest30 {
        pid: Option<u32>,
        process_started: Option<u64>,
    }
    let me = std::process::id();
    let jar = crate::pane::jar::process_of(me).expect("premise: this process's start reads");
    let json = serde_json::to_value(jar).expect("a record serializes");
    let keys: Vec<_> = json
        .as_object()
        .expect("an object")
        .keys()
        .cloned()
        .collect();
    #[cfg(target_os = "linux")]
    assert_eq!(keys, ["pid", "started", "boot_id", "start_ticks"]);
    #[cfg(target_os = "macos")]
    assert_eq!(keys, ["pid", "started", "start_us"]);
    let old: JarProcess30 = serde_json::from_value(json).expect("3.0 reads a new record");
    assert_eq!((old.pid, old.started), (jar.pid, jar.started));
    let back: JarProcess =
        serde_json::from_value(serde_json::json!({"pid": 7, "started": 9})).expect("a 3.0 record");
    assert_eq!(back.exact, crate::proc_group::Exact::NONE);

    let mut m = crate::state::sessions::parse_manifest(serde_json::json!({
        "version": 3, "id": 1, "epoch_secs": 1, "name": "ANISE", "pid": me,
        "process_started": jar.started, "projects": []
    }))
    .expect("a manifest without exact fields");
    assert_eq!(
        m.process_exact,
        crate::state::sessions::ProcessExact::default()
    );
    m.process_exact = jar.exact.into();
    let json = serde_json::to_value(&m).expect("a manifest serializes");
    assert_eq!(json["version"], 3);
    #[cfg(target_os = "linux")]
    assert_eq!(
        json["process_start_ticks"],
        jar.exact.start_ticks.expect("ticks")
    );
    #[cfg(target_os = "macos")]
    assert_eq!(json["process_start_us"], jar.exact.start_us.expect("us"));
    let old: Manifest30 = serde_json::from_value(json.clone()).expect("3.0 reads a new manifest");
    assert_eq!(
        (old.pid, old.process_started),
        (Some(me), Some(jar.started))
    );
    let again = crate::state::sessions::parse_manifest(json).expect("read back");
    assert_eq!(again.process_exact, m.process_exact);
    assert_eq!(crate::state::sessions::MANIFEST_VERSION, 3);
}

/// #1708: a program saved in another boot, by its boot id, left nothing
/// here, though a group with its id runs; one of this boot leaves its
/// survivor, ordered by ticks.
#[cfg(target_os = "linux")]
#[test]
fn a_program_of_another_boot_left_nothing_here() {
    use crate::fork_lock::Fork;
    use std::io::BufRead;
    use std::os::unix::process::CommandExt;
    let mut leader = std::process::Command::new("sh")
        .args(["-c", "sleep 60 & echo $!; read _"])
        .process_group(0)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .fork_spawn()
        .expect("a leader starts");
    let pgid = leader.id();
    let program = crate::pane::jar::process_of(pgid).expect("premise: the leader's start reads");
    let mut line = String::new();
    std::io::BufReader::new(leader.stdout.take().expect("piped"))
        .read_line(&mut line)
        .expect("the leader names its member");
    let member: u32 = line.trim().parse().expect("a pid");
    drop(leader.stdin.take());
    let _ = leader.wait();
    let other = crate::proc_group::Exact {
        boot_id: Some(uuid::Uuid::from_u128(1)),
        ..program.exact
    };
    let elsewhere = crate::proc_group::left_of_exactly(pgid, program.started, other).pids;
    let here = crate::proc_group::left_of_exactly(pgid, program.started, program.exact).pids;
    if let Some(p) = rustix::process::Pid::from_raw(i32::try_from(pgid).unwrap()) {
        let _ = rustix::process::kill_process_group(p, rustix::process::Signal::KILL);
    }
    assert!(
        elsewhere.is_empty(),
        "another boot's program left {elsewhere:?}"
    );
    assert_eq!(here, vec![member], "this boot's program's survivor");
}

/// #1708, the refuter's: an exact start of 0 is none, as a start in seconds
/// of 0 is, so a record with good seconds and a zero exact field is judged
/// by its seconds, read from a file or held in memory.
#[test]
fn a_zero_exact_start_is_none_and_the_seconds_decide() {
    let me = std::process::id();
    let mut exact = exact_fields(me, 0);
    for key in ["start_ticks", "start_us"] {
        if exact.contains_key(key) {
            exact.insert(key.into(), 0.into());
        }
    }
    let jar = record(me, exact);
    assert!(
        jar.exact.is_unread(),
        "a zero exact start read as one: {jar:?}"
    );
    assert!(runs(jar), "a live jar with a zero exact start read as gone");
    let held = JarProcess {
        exact: crate::proc_group::Exact {
            boot_id: crate::proc_group::read_of(me).exact.boot_id,
            start_ticks: Some(0),
            start_us: Some(0),
        },
        ..jar
    };
    assert!(runs(held), "a zero exact start in memory read as a start");
}

/// #1708, the refuter's (#1438's rule): an exact field of the wrong shape is
/// none, and the record holding it still loads, a jar's and a manifest's
/// alike, so no session is lost to it.
#[test]
fn a_malformed_exact_field_is_none_and_its_record_still_loads() {
    let me = std::process::id();
    let started = crate::proc_group::started_epoch_secs(me).expect("premise: its start reads");
    let bad: [(&str, serde_json::Value); 8] = [
        ("boot_id", "not-a-uuid".into()),
        ("boot_id", 42.into()),
        ("start_ticks", "12".into()),
        ("start_ticks", (-5).into()),
        ("start_ticks", 1.5.into()),
        ("start_us", "x".into()),
        ("start_us", (-1).into()),
        ("start_us", serde_json::json!([1])),
    ];
    for (key, value) in bad {
        let jar = serde_json::json!({"pid": me, "started": started, key: value});
        let jar: JarProcess = serde_json::from_value(jar)
            .unwrap_or_else(|e| panic!("a jar record with {key} {value} didn't load: {e}"));
        assert_eq!(jar.exact, crate::proc_group::Exact::NONE, "{key} {value}");
        assert!(runs(jar), "{key} {value}: a live jar read as gone");
        let manifest = crate::state::sessions::parse_manifest(serde_json::json!({
            "version": 3, "id": 1, "epoch_secs": 1, "name": "ANISE", "pid": me,
            "process_started": started, "projects": [], format!("process_{key}"): value
        }))
        .unwrap_or_else(|| panic!("a manifest with process_{key} {value} didn't load"));
        assert_eq!(
            manifest.process_exact,
            crate::state::sessions::ProcessExact::default(),
            "process_{key} {value}"
        );
    }
}

/// #1708, the refuter's round 2: this boot's id, read through
/// `this_boot`'s own path, is read again after a read that fails rather
/// than held as none.
#[test]
fn a_boot_id_read_that_fails_is_read_again() {
    use crate::proc_group::exact::this_boot_from;
    let id = uuid::Uuid::from_u128(7);
    let cell = std::sync::OnceLock::new();
    assert_eq!(this_boot_from(&cell, || None), None, "a read that fails");
    assert_eq!(
        this_boot_from(&cell, || Some(id.to_string())),
        Some(id),
        "a failed first read held for good"
    );
    assert_eq!(
        this_boot_from(&cell, || None),
        Some(id),
        "a read that worked, held"
    );
}

/// #1708: this spyc's own exact start, through `own_exact`'s own path, is
/// held only once it carries this boot's id, so a record saved after a read
/// without it gains it.
#[cfg(target_os = "linux")]
#[test]
fn own_exact_start_is_held_only_with_its_boot_id() {
    use crate::proc_group::Exact;
    let without = Exact {
        start_ticks: Some(5),
        ..Exact::NONE
    };
    let with = Exact {
        boot_id: Some(uuid::Uuid::from_u128(7)),
        ..without
    };
    let cell = std::sync::OnceLock::new();
    assert_eq!(
        crate::proc_group::own_exact_from(&cell, || without),
        without
    );
    assert_eq!(
        crate::proc_group::own_exact_from(&cell, || with),
        with,
        "a record saved later lacks its boot id"
    );
    assert_eq!(
        crate::proc_group::own_exact_from(&cell, || Exact::NONE),
        with,
        "a whole read, held"
    );
}
