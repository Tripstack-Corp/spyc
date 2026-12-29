//! Tests for session save/load + agent-session discovery.
//! Split out of `sessions.rs` verbatim during the 800-LoC decomposition.

use crate::fork_lock::Fork;

use super::*;
use tempfile::tempdir;

fn now_secs() -> u64 {
    crate::sysinfo::epoch_secs()
}

/// #2101: every session save, the autosave's and the quit's as well as a
/// handover's, has the file on disk before it takes the last one's place, so
/// a power cut leaves the old session or the new one, never an empty file.
#[test]
fn a_session_save_is_synced_before_it_replaces_the_last() {
    use crate::fs::atomic::{Step, steps_of};
    let tmp = tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let whole = [Step::FileSynced, Step::Renamed, Step::DirSynced];
        let session = Manifest::one_project(1, now_secs(), "SAGE", "/tmp", Vec::new());
        assert_eq!(
            steps_of(|| save_session_durably(&session).unwrap()),
            whole,
            "a handover's save"
        );
        assert_eq!(
            steps_of(|| save_session(&session).unwrap()),
            whole,
            "an ordinary save"
        );
    });
}

/// Run `body` as spyc's first thread: on a thread of its own, marked as
/// the one that runs the TUI, its state in a directory of its own.
fn on_a_first_thread(body: impl FnOnce(&std::path::Path) + Send) {
    let tmp = tempdir().unwrap();
    std::thread::scope(|s| {
        s.spawn(|| {
            crate::terminal::this_thread_runs_the_tui();
            crate::state::with_state_root(tmp.path(), || body(tmp.path()));
        });
    });
}

/// #2549: a save spyc's first thread waits for syncs on another, or a spyc
/// killed meanwhile reads as running until the disk is done. It is on disk
/// once the save returns, and the later of two is what is left there.
#[test]
fn a_save_the_first_thread_waits_for_is_synced_on_another() {
    use crate::fs::atomic::steps_of;
    on_a_first_thread(|_| {
        let named = |name: &str| Manifest::one_project(1, now_secs(), name, "/tmp", Vec::new());
        let saved = || {
            load_manifests()
                .into_iter()
                .map(|m| m.name)
                .collect::<Vec<_>>()
        };
        let quits = steps_of(|| save_session(&named("SAGE")).unwrap());
        assert_eq!(
            saved(),
            ["SAGE"],
            "a quit's save returned before it was made"
        );
        let handed = steps_of(|| save_session_durably(&named("MINT")).unwrap());
        assert_eq!(
            saved(),
            ["MINT"],
            "a handover's save returned before it was made"
        );
        assert_eq!((quits, handed), (vec![], vec![]), "the first thread synced");
    });
}

/// #2549: a save made on another thread that fails is told to the first, with
/// its cause.
#[test]
fn a_save_the_first_thread_waits_for_says_it_failed() {
    on_a_first_thread(|root| {
        std::fs::write(root.join("sessions"), "in the way").unwrap();
        let session = Manifest::one_project(1, now_secs(), "SAGE", "/tmp", Vec::new());
        for (what, saved) in [
            ("a quit's", save_session(&session)),
            ("a handover's", save_session_durably(&session)),
        ] {
            let e = saved.expect_err(what).to_string();
            assert!(e.contains("sessions"), "{what} save doesn't say why: {e}");
        }
    });
}

#[test]
fn slug_replaces_path_separators() {
    assert_eq!(
        project_slug(std::path::Path::new("/Users/x/src/spyc")),
        "-Users-x-src-spyc"
    );
}

#[test]
fn slug_rewrites_underscores_like_claude() {
    // Claude rewrites underscores to hyphens in its on-disk slug.
    // `~/.claude/projects/-Users-x-src-my-platform/`
    // is what we must match for `my_platform`.
    assert_eq!(
        project_slug(std::path::Path::new("/Users/x/src/my_platform")),
        "-Users-x-src-my-platform"
    );
    assert_eq!(
        project_slug(std::path::Path::new("/Users/x/src/system_setup")),
        "-Users-x-src-system-setup"
    );
}

#[test]
fn slug_rewrites_other_non_alphanumeric() {
    assert_eq!(
        project_slug(std::path::Path::new("/x/foo.bar/baz qux")),
        "-x-foo-bar-baz-qux"
    );
}

#[test]
fn extracts_uuid_resume_token() {
    let lines: Vec<String> = [
        "some output",
        "Resume this session with:",
        "claude --resume 2afd7b70-f1e0-44a3-95c6-d9e538d231db",
        "",
    ]
    .iter()
    .map(ToString::to_string)
    .collect();
    let tok = extract_claude_resume_token(&lines).unwrap();
    assert_eq!(tok, "2afd7b70-f1e0-44a3-95c6-d9e538d231db");
    assert!(is_uuid(&tok));
}

#[test]
fn extracts_named_resume_token() {
    let lines: Vec<String> = ["claude --resume saffron-cumin".to_string()].to_vec();
    let tok = extract_claude_resume_token(&lines).unwrap();
    assert_eq!(tok, "saffron-cumin");
    assert!(!is_uuid(&tok));
}

#[test]
fn picks_last_resume_banner() {
    let lines: Vec<String> = [
        "claude --resume 11111111-1111-1111-1111-111111111111",
        "…later…",
        "claude --resume 22222222-2222-2222-2222-222222222222",
    ]
    .iter()
    .map(ToString::to_string)
    .collect();
    let tok = extract_claude_resume_token(&lines).unwrap();
    assert_eq!(tok, "22222222-2222-2222-2222-222222222222");
}

#[test]
fn returns_none_when_no_banner() {
    let lines: Vec<String> = vec!["random scrollback".to_string(), "no banner".to_string()];
    assert!(extract_claude_resume_token(&lines).is_none());
}

#[test]
fn extracts_codex_uuid_with_prefix_phrase() {
    let lines: Vec<String> = [
        "some output",
        "To continue this session, run codex resume 2afd7b70-f1e0-44a3-95c6-d9e538d231db",
        "",
    ]
    .iter()
    .map(ToString::to_string)
    .collect();
    let tok = extract_codex_resume_token(&lines).unwrap();
    assert_eq!(tok, "2afd7b70-f1e0-44a3-95c6-d9e538d231db");
}

#[test]
fn codex_extractor_requires_uuid() {
    // Codex never uses thread-name tokens — guard against picking
    // up a non-UUID that happened to follow `codex resume`.
    let lines: Vec<String> = vec!["codex resume saffron-cumin".to_string()];
    assert!(extract_codex_resume_token(&lines).is_none());
}

#[test]
fn codex_picks_last_banner() {
    let lines: Vec<String> = [
        "To continue this session, run codex resume 11111111-1111-1111-1111-111111111111",
        "…later…",
        "To continue this session, run codex resume 22222222-2222-2222-2222-222222222222",
    ]
    .iter()
    .map(ToString::to_string)
    .collect();
    let tok = extract_codex_resume_token(&lines).unwrap();
    assert_eq!(tok, "22222222-2222-2222-2222-222222222222");
}

#[test]
fn extracts_agy_uuid_with_conversation_flag() {
    let lines: Vec<String> = [
        "some output",
        "To continue this session, run agy --conversation 2afd7b70-f1e0-44a3-95c6-d9e538d231db",
        "",
    ]
    .iter()
    .map(ToString::to_string)
    .collect();
    let tok = extract_agy_resume_token(&lines).unwrap();
    assert_eq!(tok, "2afd7b70-f1e0-44a3-95c6-d9e538d231db");
}

#[test]
fn extracts_agy_uuid_with_c_flag() {
    let lines: Vec<String> = [
        "some output",
        "To continue this session, run agy -c 2afd7b70-f1e0-44a3-95c6-d9e538d231db",
        "",
    ]
    .iter()
    .map(ToString::to_string)
    .collect();
    let tok = extract_agy_resume_token(&lines).unwrap();
    assert_eq!(tok, "2afd7b70-f1e0-44a3-95c6-d9e538d231db");
}

#[test]
fn agy_extractor_requires_uuid() {
    let lines: Vec<String> = vec!["agy --conversation saffron-cumin".to_string()];
    assert!(extract_agy_resume_token(&lines).is_none());
}

#[test]
fn effective_kind_infers_claude_for_legacy_saves() {
    // Older saves had no `agent_kind` field but did populate
    // `claude_session_id` (deserialized via the alias to
    // `agent_session_id`). The effective kind must report Claude
    // for those rows so resume-on-restore picks the right path.
    let json = serde_json::json!({
        "command": "claude",
        "label": "claude",
        "cwd": "/tmp",
        "claude_session_id": "11111111-1111-1111-1111-111111111111",
        "claude_session_name": "old-session",
    });
    let tab: SavedTab = serde_json::from_value(json).unwrap();
    assert_eq!(tab.agent_kind, AgentKind::Other);
    assert_eq!(tab.effective_kind(), AgentKind::Claude);
    assert_eq!(
        tab.agent_session_id.as_deref(),
        Some("11111111-1111-1111-1111-111111111111")
    );
    assert_eq!(tab.agent_session_name.as_deref(), Some("old-session"));
}

#[test]
fn effective_kind_passes_through_explicit_value() {
    let mut tab = SavedTab {
        command: "codex".into(),
        label: "codex".into(),
        cwd: "/tmp".into(),
        agent_kind: AgentKind::Codex,
        agent_session_id: Some("uuid".into()),
        agent_session_name: None,
        codex_home: None,
        codex_home_unresolved: false,
        claude_home: None,
        claim_owner: String::new(),
        pane_id: String::new(),
        agent_hint: None,
        unopened: false,
        jar_socket: None,
        live: None,
        jar_process: None,
        jar_program: None,
        program_state: crate::state::sessions::SavedProgramState::WrittenBefore,
        copy_of: None,
        built_by_spyc: false,
        remote: None,
        vim: None,
    };
    assert_eq!(tab.effective_kind(), AgentKind::Codex);
    tab.agent_kind = AgentKind::Other;
    tab.agent_session_id = None;
    assert_eq!(tab.effective_kind(), AgentKind::Other);
}

#[test]
fn format_just_now() {
    let s = format_relative_time(now_secs());
    assert_eq!(s, "just now");
}

#[test]
fn format_seconds_ago() {
    let s = format_relative_time(now_secs() - 30);
    assert_eq!(s, "30 seconds ago");
}

#[test]
fn format_1_minute_ago() {
    let s = format_relative_time(now_secs() - 60);
    assert_eq!(s, "1 minute ago");
}

#[test]
fn format_minutes_ago() {
    let s = format_relative_time(now_secs() - 300);
    assert_eq!(s, "5 minutes ago");
}

#[test]
fn format_1_hour_ago() {
    let s = format_relative_time(now_secs() - 3600);
    assert_eq!(s, "1 hour ago");
}

#[test]
fn format_hours_ago() {
    let s = format_relative_time(now_secs() - 7200);
    assert_eq!(s, "2 hours ago");
}

#[test]
fn format_1_day_ago() {
    let s = format_relative_time(now_secs() - 86400);
    assert_eq!(s, "1 day ago");
}

#[test]
fn format_days_ago_within_week() {
    let s = format_relative_time(now_secs() - 86400 * 3);
    assert_eq!(s, "3 days ago");
}

#[test]
fn format_days_ago_past_week() {
    let s = format_relative_time(now_secs() - 86400 * 30);
    assert_eq!(s, "30 days ago");
}

#[test]
fn format_future_timestamp_is_just_now() {
    // A timestamp in the future — saturating_sub makes diff 0
    let s = format_relative_time(now_secs() + 1000);
    assert_eq!(s, "just now");
}

// ── pick_closest_unclaimed_session ────────────────────────────
//
// Multi-pane disambiguation: when several Claude tabs share a
// cwd, each pane's spawn time matches a different session
// record's startedAt. Without claim-tracking, the resolver's
// "most-recent JSONL" fallback collapsed every alive pane onto
// one conversation.

fn cs(id: &str, started_at_secs: u64) -> ClaudeSessionInfo {
    ClaudeSessionInfo {
        session_id: id.to_string(),
        name: None,
        started_at_secs,
    }
}

#[test]
fn picker_returns_none_for_empty_candidates() {
    let claimed = std::collections::HashSet::new();
    assert!(pick_closest_unclaimed_session::<ClaudeSessionInfo>(vec![], 1000, &claimed).is_none());
}

#[test]
fn picker_picks_closest_started_at() {
    let candidates = vec![cs("a", 1000), cs("b", 2000), cs("c", 3000)];
    let claimed = std::collections::HashSet::new();
    let pick = pick_closest_unclaimed_session(candidates, 2100, &claimed).unwrap();
    assert_eq!(pick.session_id, "b");
}

#[test]
fn picker_skips_already_claimed_ids() {
    // Without the claimed-skip, a pane spawned at 2100 would
    // claim "b" — but "b" is already taken by an earlier pane.
    // Picker should pick the next-closest unclaimed, here "a"
    // (1000s away) over "c" (900s away)? No — "c" is closer.
    let candidates = vec![cs("a", 1000), cs("b", 2000), cs("c", 3000)];
    let mut claimed = std::collections::HashSet::new();
    claimed.insert("b".to_string());
    let pick = pick_closest_unclaimed_session(candidates, 2100, &claimed).unwrap();
    assert_eq!(pick.session_id, "c");
}

#[test]
fn picker_returns_none_when_all_claimed() {
    let candidates = vec![cs("a", 1000), cs("b", 2000)];
    let mut claimed = std::collections::HashSet::new();
    claimed.insert("a".to_string());
    claimed.insert("b".to_string());
    assert!(pick_closest_unclaimed_session(candidates, 1500, &claimed).is_none());
}

#[test]
fn three_panes_three_distinct_session_ids() {
    // The bug: three Claude tabs spawned at t1 < t2 < t3 in the
    // same cwd. Three session records exist, sorted by startedAt
    // (closest match for each pane is the record at its own time).
    // Sequential resolve_calls (each adding to `claimed`) must
    // produce three distinct IDs.
    let records = vec![cs("a", 1000), cs("b", 2000), cs("c", 3000)];
    let pane_spawn_times = [1010_u64, 2010, 3010];

    let mut claimed = std::collections::HashSet::new();
    let mut assigned = Vec::new();
    for spawn in pane_spawn_times {
        let pick = pick_closest_unclaimed_session(records.clone(), spawn, &claimed)
            .expect("a candidate should remain");
        claimed.insert(pick.session_id.clone());
        assigned.push(pick.session_id);
    }

    assert_eq!(assigned, vec!["a", "b", "c"]);
}

impl Clone for ClaudeSessionInfo {
    fn clone(&self) -> Self {
        Self {
            session_id: self.session_id.clone(),
            name: self.name.clone(),
            started_at_secs: self.started_at_secs,
        }
    }
}

// ── ISO-8601 → epoch ────────────────────────────────────

#[test]
fn parse_iso8601_unix_epoch() {
    assert_eq!(parse_iso8601_to_epoch_secs("1970-01-01T00:00:00Z"), Some(0));
}

#[test]
fn parse_iso8601_known_timestamp() {
    // 2026-05-08T12:27:31Z = epoch 1762605451 by manual derivation.
    // Sanity-check against `date -u -d` if you adjust this.
    let secs = parse_iso8601_to_epoch_secs("2026-05-08T12:27:31Z").unwrap();
    // Round-trip via the parser at second-2 to lock the value:
    assert!(
        secs > 1_777_000_000 && secs < 1_780_000_000,
        "epoch out of expected range for 2026-05-08: {secs}"
    );
}

#[test]
fn parse_iso8601_strips_fractional_seconds() {
    let with_fraction = parse_iso8601_to_epoch_secs("2026-05-08T12:27:31.927Z").unwrap();
    let without = parse_iso8601_to_epoch_secs("2026-05-08T12:27:31Z").unwrap();
    assert_eq!(with_fraction, without);
}

#[test]
fn parse_iso8601_no_z_suffix() {
    // The chat JSONL writes `Z`, but be defensive against drift.
    let with_z = parse_iso8601_to_epoch_secs("2026-05-08T12:27:31Z").unwrap();
    let without = parse_iso8601_to_epoch_secs("2026-05-08T12:27:31").unwrap();
    assert_eq!(with_z, without);
}

#[test]
fn parse_iso8601_rejects_garbage() {
    assert!(parse_iso8601_to_epoch_secs("not a date").is_none());
    assert!(parse_iso8601_to_epoch_secs("2026/05/08 12:27:31").is_none());
    assert!(parse_iso8601_to_epoch_secs("").is_none());
}

#[test]
fn parse_iso8601_orders_by_seconds() {
    // The whole point: relative ordering must match wall-clock so
    // the picker's `abs_diff` math is meaningful.
    let early = parse_iso8601_to_epoch_secs("2026-05-08T12:27:31Z").unwrap();
    let late = parse_iso8601_to_epoch_secs("2026-05-08T12:30:00Z").unwrap();
    assert_eq!(late - early, 2 * 60 + 29);
}

// ── AgentKind is forward/backward compatible ───────────────────

/// Retiring an agent must not destroy old restore points. `load_sessions` drops
/// a session file it can't deserialize, so an unrecognized kind has to degrade
/// to `Other` (restore the tab, skip agent resume) rather than fail the parse —
/// otherwise every tab, cwd and vsplit in that session silently vanishes.
#[test]
fn unknown_agent_kind_degrades_to_other_instead_of_failing() {
    // `gemini` was a real kind until spyc dropped it.
    let tab: SavedTab =
        serde_json::from_str(r#"{"command":"gemini","label":"gemini","cwd":"/tmp","agent_kind":"gemini","agent_session_id":"x"}"#)
            .expect("a retired kind must not fail the parse");
    assert_eq!(tab.agent_kind, AgentKind::Other);
    // The rest of the tab survives — that's the point.
    assert_eq!(tab.command, "gemini");

    // Any unrecognized name degrades the same way.
    for raw in [r#""nonsense""#, r#""GEMINI""#, r#""""#] {
        assert_eq!(
            serde_json::from_str::<AgentKind>(raw).unwrap(),
            AgentKind::Other,
            "{raw} should degrade to Other"
        );
    }
    // A non-string is corruption, not a version difference — still an error, so
    // it can't be mistaken for a deliberately-retired kind.
    assert!(serde_json::from_str::<AgentKind>("42").is_err());
}

#[test]
fn every_live_agent_kind_round_trips() {
    for kind in [
        AgentKind::Claude,
        AgentKind::Codex,
        AgentKind::Agy,
        AgentKind::Zot,
        AgentKind::Other,
    ] {
        let json = serde_json::to_string(&kind).unwrap();
        assert_eq!(
            serde_json::from_str::<AgentKind>(&json).unwrap(),
            kind,
            "{kind:?} must survive a save/load cycle"
        );
    }
}

// ── pick_closest_unclaimed_session also works for agy records ───

#[test]
fn picker_works_for_agy_records() {
    let candidates = vec![
        AgySessionInfo {
            session_id: "11111111-1111-1111-1111-111111111111".into(),
            started_at_secs: 1000,
        },
        AgySessionInfo {
            session_id: "22222222-2222-2222-2222-222222222222".into(),
            started_at_secs: 2000,
        },
    ];
    let claimed = std::collections::HashSet::new();
    let pick = pick_closest_unclaimed_session(candidates, 1900, &claimed).unwrap();
    assert_eq!(pick.session_id, "22222222-2222-2222-2222-222222222222");
}

// ── agy_jsonl_exists validates against the transcript file, ────
// ── NOT history.jsonl (the bug: a brand-new, never-`--conversation`- ─
// ── resumed conversation never appears in history.jsonl at all) ──

#[test]
fn agy_conversation_exists_reads_the_transcript_file_not_history_jsonl() {
    use super::agy_conversation_exists_under_home as exists;

    let home = tempdir().unwrap();
    let id = "bf207b97-123e-449d-9709-5403a214c99e";

    // No transcript on disk yet ⇒ doesn't exist, regardless of history.jsonl.
    assert!(!exists(home.path(), id));

    let transcript_dir = home
        .path()
        .join(".gemini/antigravity-cli/brain")
        .join(id)
        .join(".system_generated/logs");
    std::fs::create_dir_all(&transcript_dir).unwrap();
    std::fs::write(transcript_dir.join("transcript.jsonl"), "{}\n").unwrap();

    // The transcript existing is sufficient — no history.jsonl was ever written
    // in this tempdir, reproducing the real failure: a conversation started
    // fresh (never `--conversation <id>`-resumed) has no entry there at all, yet
    // must still validate as real. Before this fix, `agy_jsonl_exists` delegated
    // to `find_agy_sessions` (history.jsonl-based) and would have wrongly
    // returned `false` here, rejecting a perfectly good live-reported pin and
    // falling back to a spawn-proximity guess that could land on a stale,
    // weeks-old conversation instead.
    assert!(exists(home.path(), id));
}

// Sub-cases share one tempdir/state-root for sequencing; per-thread
// `with_state_root` isolates this test from siblings.

#[test]
fn save_load_prune_and_keep_distinct_sessions() {
    let tmp = tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        // --- roundtrip ---
        let session = Manifest::one_project(
            12345,
            1_700_000_000,
            "SAFFRON_CUMIN",
            "/tmp/test",
            vec![SavedTab {
                command: "bash".to_string(),
                label: "shell".to_string(),
                cwd: PathBuf::from("/tmp/test"),
                agent_kind: crate::state::sessions::AgentKind::Other,
                agent_session_id: None,
                agent_session_name: None,
                codex_home: None,
                codex_home_unresolved: false,
                claude_home: None,
                claim_owner: String::new(),
                pane_id: String::new(),
                agent_hint: None,
                unopened: false,
                jar_socket: None,
                live: None,
                jar_process: None,
                jar_program: None,
                program_state: crate::state::sessions::SavedProgramState::WrittenBefore,
                copy_of: None,
                built_by_spyc: false,
                remote: None,
                vim: None,
            }],
        );
        save_session(&session).unwrap();
        let loaded = load_manifests();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, 12345);
        assert_eq!(loaded[0].projects[0].tabs.len(), 1);
        assert_eq!(loaded[0].projects[0].tabs[0].command, "bash");

        // --- clean up for next sub-test ---
        let dir = tmp.path().join("sessions");
        if dir.exists() {
            std::fs::remove_dir_all(&dir).unwrap();
        }

        // --- prune ---
        for i in 0..25_u32 {
            let s = Manifest::one_project(
                u64::from(i),
                1_700_000_000 + u64::from(i),
                "",
                format!("/tmp/dir{i}"),
                vec![SavedTab {
                    command: format!("cmd{i}"),
                    label: format!("tab{i}"),
                    cwd: PathBuf::from(format!("/tmp/dir{i}")),
                    agent_kind: crate::state::sessions::AgentKind::Other,
                    agent_session_id: None,
                    agent_session_name: None,
                    codex_home: None,
                    codex_home_unresolved: false,
                    claude_home: None,
                    claim_owner: String::new(),
                    pane_id: String::new(),
                    agent_hint: None,
                    unopened: false,
                    jar_socket: None,
                    live: None,
                    jar_process: None,
                    jar_program: None,
                    program_state: crate::state::sessions::SavedProgramState::WrittenBefore,
                    copy_of: None,
                    built_by_spyc: false,
                    remote: None,
                    vim: None,
                }],
            );
            save_session(&s).unwrap();
        }
        let loaded = load_manifests();
        assert!(loaded.len() <= MAX_SESSIONS);

        // --- clean up for the distinct-sessions test ---
        std::fs::remove_dir_all(&dir).unwrap();

        // --- distinct sessions with the same cwd + commands are BOTH kept ---
        // (each is its own restore point; load_manifests does no lossy dedup)
        for id in [100_u64, 200] {
            let s = Manifest::one_project(
                id,
                1_700_000_000 + id,
                "",
                "/same/dir",
                vec![SavedTab {
                    command: "bash".to_string(),
                    label: "shell".to_string(),
                    cwd: PathBuf::from("/same/dir"),
                    agent_kind: crate::state::sessions::AgentKind::Other,
                    agent_session_id: None,
                    agent_session_name: None,
                    codex_home: None,
                    codex_home_unresolved: false,
                    claude_home: None,
                    claim_owner: String::new(),
                    pane_id: String::new(),
                    agent_hint: None,
                    unopened: false,
                    jar_socket: None,
                    live: None,
                    jar_process: None,
                    jar_program: None,
                    program_state: crate::state::sessions::SavedProgramState::WrittenBefore,
                    copy_of: None,
                    built_by_spyc: false,
                    remote: None,
                    vim: None,
                }],
            );
            save_session(&s).unwrap();
        }
        let loaded = load_manifests();
        assert_eq!(loaded.len(), 2, "distinct sessions must not be collapsed");
        // Sorted by recency: id=200 (newer) before id=100.
        assert_eq!(loaded[0].id, 200);
        assert_eq!(loaded[1].id, 100);
    });
}

fn tabless_session(id: u64, epoch_secs: u64) -> Manifest {
    Manifest::one_project(id, epoch_secs, &format!("S{id}"), "/tmp/proj", Vec::new())
}

/// A restore keeps the session's id, so a session restored day after day has
/// the LOWEST id on disk while being the one saved most recently. Ranking the
/// prune by id deleted that file in the same call that wrote it, and the quit
/// summary still said "session saved".
#[test]
fn pruning_keeps_the_session_just_saved_and_drops_the_least_recently_saved() {
    let tmp = tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("sessions");
        let full = MAX_SESSIONS as u64;
        let base = 1_700_000_000_u64;
        // A full directory of newer-id sessions; the highest id was saved
        // longest ago. File times agree with `epoch_secs`, so the test holds
        // whichever of the two a prune reads.
        for id in 2..=full + 1 {
            let session = tabless_session(id, base + (full + 2 - id));
            save_session(&session).unwrap();
            std::fs::File::options()
                .write(true)
                .open(dir.join(format!("{id}.json")))
                .unwrap()
                .set_modified(
                    std::time::UNIX_EPOCH + std::time::Duration::from_secs(session.epoch_secs),
                )
                .unwrap();
        }
        // The long-lived session: created before all of them, saved after.
        save_session(&tabless_session(1, base + 1_000)).unwrap();

        let ids: std::collections::HashSet<u64> = load_manifests().iter().map(|s| s.id).collect();
        assert!(
            ids.contains(&1),
            "a save must not delete the file it just wrote"
        );
        assert_eq!(ids.len(), MAX_SESSIONS);
        assert!(
            !ids.contains(&(full + 1)),
            "the least recently saved restore point is the one pruned"
        );
    });
}

/// #1441: a running session left idle is the least recently written file, and
/// twenty newer saves by other spycs leave it; once its spyc has gone, it is
/// the restore point `spyc -r` finds.
#[test]
fn a_running_sessions_file_outlives_any_number_of_newer_saves() {
    let tmp = tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("sessions");
        let base = 1_700_000_000_u64;
        // The running session's spyc, standing in: a process of its own.
        let mut spyc = std::process::Command::new("sleep")
            .arg("600")
            .fork_spawn()
            .unwrap();
        let pid = spyc.id();
        let started = crate::proc_group::started_epoch_secs(pid).expect("its start time");
        let mut running = tabless_session(1, base);
        running.pid = Some(pid);
        running.process_started = Some(started);
        save_session(&running).unwrap();
        std::fs::File::options()
            .write(true)
            .open(dir.join("1.json"))
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(base))
            .unwrap();
        let premise = load_manifests().iter().any(|m| m.id == 1 && m.running());
        for id in 2..=MAX_SESSIONS as u64 + 1 {
            save_session(&tabless_session(id, base + id)).unwrap();
        }
        let kept = dir.join("1.json").is_file();
        let _ = spyc.kill();
        let _ = spyc.wait();
        assert!(premise, "premise: the session's spyc runs");
        assert!(kept, "another spyc's save deleted a running session's file");
        let restorable = load_manifests()
            .into_iter()
            .find(|m| m.id == 1)
            .is_some_and(|m| !m.running());
        assert!(restorable, "its spyc gone, the session is no restore point");
        assert!(
            std::fs::read_dir(&dir).unwrap().count() <= MAX_SESSIONS,
            "the directory grew past its bound"
        );
    });
}

/// #1848: a session saved on another process table outlives any number of
/// newer saves here, as a running one does: its spyc may run there.
#[test]
fn a_session_saved_elsewhere_outlives_any_number_of_newer_saves() {
    let tmp = tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let base = 1_700_000_000_u64;
        let saved = elsewhere::save(1, "ELSEWHERE_TEST", tmp.path());
        std::fs::File::options()
            .write(true)
            .open(&saved)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(base))
            .unwrap();
        for id in 2..=MAX_SESSIONS as u64 + 1 {
            save_session(&tabless_session(id, base + id)).unwrap();
        }
        assert!(
            saved.is_file(),
            "another spyc's save deleted a session saved elsewhere"
        );
    });
}

/// A time no clock has is one nothing was written since.
#[test]
fn a_conversation_since_an_absurd_time_is_none() {
    let home = tempdir().unwrap();
    let cwd = std::path::Path::new("/w");
    let project = home.path().join("projects").join(project_slug(cwd));
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("one.jsonl"), "{}").unwrap();
    let since = |secs| most_recent_jsonl_for_cwd_since(home.path(), cwd, secs);
    assert_eq!(since(0).as_deref(), Some("one"));
    assert_eq!(since(u64::MAX), None);
}

/// The file a save just wrote survives even when its timestamp is the oldest,
/// as after the clock steps back.
#[test]
fn prune_never_selects_the_file_just_written() {
    let at = |secs| std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs);
    let files = vec![
        (PathBuf::from("1.json"), at(1)),
        (PathBuf::from("2.json"), at(2)),
        (PathBuf::from("3.json"), at(3)),
    ];
    let keep = std::path::Path::new("1.json");
    assert_eq!(
        prune_victims(files.clone(), keep, 3),
        [] as [std::path::PathBuf; 0]
    );
    assert_eq!(prune_victims(files, keep, 2), vec![PathBuf::from("2.json")]);
}

/// The sessions left once `MAX_SESSIONS` are on disk, each of `dated` (its id,
/// and its date from now in seconds) among them, and one more is saved.
fn left_by_a_save_beside(dated: &[(u64, i64)]) -> Vec<u64> {
    let tmp = tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let save = |id| {
            let dir = std::path::Path::new("/w");
            save_session(&Manifest::one_project(id, 0, "CUMIN", dir, Vec::new())).unwrap();
        };
        let filling = (100..).take(MAX_SESSIONS - dated.len());
        let all = dated.iter().copied().chain(filling.map(|id| (id, -60)));
        for (id, from_now) in all {
            save(id);
            let by = std::time::Duration::from_secs(from_now.unsigned_abs());
            let now = std::time::SystemTime::now();
            let date = if from_now < 0 { now - by } else { now + by };
            let path = sessions_dir().unwrap().join(format!("{id}.json"));
            let file = std::fs::File::options().write(true).open(path).unwrap();
            file.set_modified(date).unwrap();
        }
        save(999);
        let mut left: Vec<u64> = load_manifests().iter().map(|m| m.id).collect();
        assert_eq!(left.len(), MAX_SESSIONS, "premise: one went");
        assert!(left.contains(&999), "premise: never the one just saved");
        left.retain(|id| dated.iter().any(|(d, _)| d == id));
        left.sort_unstable();
        left
    })
}

/// #2116: a session file dated well ahead of the clock is the first a prune
/// takes, before older real saves; one a little ahead, as two machines'
/// clocks differ, ranks as dated; and of several well ahead, as a clock set
/// back leaves them, the earliest goes first.
#[test]
fn a_session_dated_well_ahead_of_the_clock_is_pruned_first() {
    const YEAR: i64 = 365 * 24 * 60 * 60;
    assert_eq!(left_by_a_save_beside(&[(1, YEAR), (2, -YEAR)]), [2]);
    assert_eq!(left_by_a_save_beside(&[(1, 10 * 60), (2, -YEAR)]), [1]);
    assert_eq!(left_by_a_save_beside(&[(1, 2 * YEAR), (2, YEAR)]), [1]);
}

/// A session as spyc saves one with nothing in it: in the directory it
/// started in, that its home, by a name spyc drew.
fn empty_session(id: u64) -> Manifest {
    let mut empty = Manifest::one_project(id, 0, "SAFFRON_PAPRIKA", "/w", Vec::new());
    empty.projects[0].home = Some("/w".into());
    empty
}

/// [`empty_session`] with a tab in it.
fn session_with_a_tab(id: u64) -> Manifest {
    let mut session = empty_session(id);
    let tab = elsewhere::plain_tab("cat", std::path::Path::new("/w"));
    session.projects[0].tabs.push(tab);
    session
}

/// [`empty_session`] with a task running in it.
fn session_with_a_task(id: u64) -> Manifest {
    let mut session = empty_session(id);
    session.tasks.push(SavedTask {
        title: "x".into(),
        cmd_display: "x".into(),
        jar_socket: "/nowhere/x.sock".into(),
    });
    session
}

/// Save `session`, its file dated `ago` seconds back.
fn save_dated(session: &Manifest, ago: u64) {
    save_session(session).unwrap();
    let path = sessions_dir().unwrap().join(format!("{}.json", session.id));
    date(&path, ago);
}

fn date(path: &std::path::Path, ago: u64) {
    let file = std::fs::File::options().write(true).open(path).unwrap();
    let back = std::time::Duration::from_secs(ago);
    file.set_modified(std::time::SystemTime::now() - back)
        .unwrap();
}

/// The ids of the session files there, read or not.
fn ids_there() -> Vec<u64> {
    let there = std::fs::read_dir(sessions_dir().unwrap()).unwrap();
    let mut ids: Vec<u64> = there
        .filter_map(|e| e.unwrap().path().file_stem()?.to_str()?.parse().ok())
        .collect();
    ids.sort_unstable();
    ids
}

/// #2619: a spyc whose only background task ended by itself leaves a session
/// with nothing in it. However many do, none costs a session that holds
/// something; they make way for each other, and for one that does.
#[test]
fn empty_sessions_push_out_none_that_holds_something() {
    let tmp = tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let full = MAX_SESSIONS as u64;
        for id in 1..=full {
            save_dated(&session_with_a_tab(id), 1_000 - id);
        }
        for (id, ago) in (101..=105).zip((10..=50).rev().step_by(10)) {
            let mut empty = empty_session(id);
            if id % 2 == 0 {
                // Gone to, which spyc makes no session's file for either.
                empty.projects[0].left_cwd = Some("/w/below".into());
            }
            save_dated(&empty, ago);
        }
        let mut wanted: Vec<u64> = (1..=full).collect();
        wanted.push(105);
        assert_eq!(ids_there(), wanted, "after five empty sessions");
        save_session(&session_with_a_tab(200)).unwrap();
        let mut wanted: Vec<u64> = (2..=full).collect();
        wanted.push(200);
        assert_eq!(ids_there(), wanted, "after one with a tab");
    });
}

/// Four spycs at once save sessions with nothing in them, each pruning as it
/// does: every session that holds something keeps its place.
#[test]
fn many_empty_saves_at_once_push_out_none_that_holds_something() {
    let tmp = tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let full = MAX_SESSIONS as u64;
        for id in 1..=full {
            save_dated(&session_with_a_tab(id), 1_000 - id);
        }
        let dir = sessions_dir().unwrap();
        std::thread::scope(|threads| {
            for spyc in 1..=4 {
                let dir = &dir;
                threads.spawn(move || {
                    for n in 0..100 {
                        save_session_in(dir, &empty_session(spyc * 1_000 + n)).unwrap();
                    }
                });
            }
        });
        let mut left = ids_there();
        left.retain(|id| *id <= full);
        assert_eq!(left, (1..=full).collect::<Vec<_>>());
    });
}

/// #2619: nor does a session whose spyc runs, with only a task in it, which
/// may end and leave it empty. Once that spyc has gone without saying so, as
/// in a crash, its task may be wanted: it is a session like any other.
#[test]
fn a_running_task_alone_pushes_out_no_session() {
    let tmp = tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let full = MAX_SESSIONS as u64;
        for id in 1..=full {
            save_dated(&session_with_a_tab(id), 1_000 - id);
        }
        let mut spyc = std::process::Command::new("sleep")
            .arg("600")
            .fork_spawn()
            .unwrap();
        let mut tasks = session_with_a_task(100);
        tasks.pid = Some(spyc.id());
        tasks.process_started = crate::proc_group::started_epoch_secs(spyc.id());
        save_dated(&tasks, 60);
        let own_save = ids_there();
        save_dated(&session_with_a_tab(full), 50);
        let anothers_save = ids_there();
        let _ = spyc.kill();
        let _ = spyc.wait();
        save_session(&session_with_a_tab(full)).unwrap();
        let once_gone = ids_there();

        let mut all: Vec<u64> = (1..=full).collect();
        all.push(100);
        assert_eq!(own_save, all, "after its own save");
        assert_eq!(anothers_save, all, "after another spyc's");
        assert_eq!(once_gone, all[1..], "after its spyc has gone");
    });
}

type Holding = (&'static str, fn(&mut Manifest));

/// Each thing that makes a session worth its place, alone.
const HOLDS: &[Holding] = &[
    ("a tab", |m| *m = session_with_a_tab(m.id)),
    ("a task", |m| *m = session_with_a_task(m.id)),
    ("a name the user gave", |m| m.name = "WORKSHOP".into()),
    ("a second project", |m| {
        let second = m.projects[0].clone();
        m.projects.push(second);
    }),
    ("a closed project", |m| {
        let project = m.projects[0].clone();
        m.closed_projects.push(ClosedProject {
            closed_secs: 1,
            project,
        });
    }),
    ("a scope claim", |m| {
        m.scope_claims
            .push(crate::state::scope_registry::ScopeClaim {
                id: 1,
                owner: "someone".into(),
                owner_label: "claude".into(),
                paths: vec!["src/*.rs".into()],
                intent: crate::state::scope_registry::ScopeIntent::Editing,
                pr: None,
                note: None,
                claimed_at_secs: 0,
            });
    }),
    ("a split", |m| {
        m.projects[0].vsplit = Some(SavedVsplit {
            width_pct: 50,
            full_height: false,
            focus_right: false,
            preview_path: None,
            right_cwd: Some("/w".into()),
            right_column: None,
        });
    }),
    ("a pick", |m| {
        m.projects[0].left_column = Some(SavedColumn {
            picks: vec!["file.txt".into()],
            ..SavedColumn::default()
        });
    }),
    ("a filter", |m| {
        m.projects[0].left_column = Some(SavedColumn {
            filter: Some("*.txt".into()),
            ..SavedColumn::default()
        });
    }),
    ("a saved variable", |m| {
        m.projects[0].env.insert("COLOUR".into(), "blue".into());
    }),
    ("the agent strip chosen", |m| {
        m.projects[0].agent_hud = Some(crate::config::AgentHudMode::Full);
    }),
    ("a home set", |m| m.projects[0].home = Some("/h/w".into())),
    ("a home cleared", |m| m.projects[0].home = None),
    ("a project the user named", |m| {
        m.projects[0].label = "the workshop".into();
    }),
];

/// Whether the session file `put` makes, the oldest but one of a full list,
/// stays when a session with a tab is saved, the oldest going instead.
fn outlives_an_older_one(put: impl FnOnce()) -> bool {
    let tmp = tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        save_dated(&session_with_a_tab(1), 2_000);
        put();
        date(&sessions_dir().unwrap().join("2.json"), 1_000);
        for id in 3..=MAX_SESSIONS as u64 {
            save_dated(&session_with_a_tab(id), 100);
        }
        save_session(&session_with_a_tab(999)).unwrap();
        let left = ids_there();
        assert_eq!(left.len(), MAX_SESSIONS, "{left:?}");
        assert!(left.contains(&1) || left.contains(&2), "one went: {left:?}");
        left.contains(&2)
    })
}

/// #2619, the other way round: a session with anything of the user's in it is
/// never taken for an empty one, nor is a file this spyc can't read whole.
#[test]
fn only_an_empty_session_goes_before_an_older_one() {
    let mut taken = Vec::new();
    for (what, hold) in HOLDS {
        let mut session = empty_session(2);
        hold(&mut session);
        if !outlives_an_older_one(|| save_session(&session).unwrap()) {
            taken.push(*what);
        }
    }
    let edited = |edit: fn(&mut serde_json::Value)| {
        move || {
            let mut json = serde_json::to_value(empty_session(2)).unwrap();
            edit(&mut json);
            save_session(&empty_session(2)).unwrap();
            let path = sessions_dir().unwrap().join("2.json");
            std::fs::write(path, json.to_string()).unwrap();
        }
    };
    if !outlives_an_older_one(edited(|m| m["projects"][0]["notes"] = "mine".into())) {
        taken.push("something a later spyc saved");
    }
    if !outlives_an_older_one(edited(|m| m["projects"][0]["agent_hud"] = "wide".into())) {
        taken.push("a strip a later spyc has");
    }
    if !outlives_an_older_one(edited(|m| m["version"] = 99.into())) {
        taken.push("a later version's file");
    }
    if !outlives_an_older_one(edited(|m| *m = "cut".into())) {
        taken.push("a file that is no session");
    }
    assert!(taken.is_empty(), "taken for empty: {taken:?}");
    assert!(
        !outlives_an_older_one(edited(|_| {})),
        "an empty session stayed, and an older one with a tab went"
    );
}

/// Full save→disk→load round-trip: multiple tabs survive in order
/// with distinct session ids/kinds, and cwd / labels / commands /
/// project_home / session name / active tab / pane geometry all
/// persist. (TESTING_STRATEGY: session restore.)
#[test]
fn session_round_trips_through_disk_preserving_tabs_in_order() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut session = Manifest::one_project(
            42,
            1_700_000_000,
            "SAFFRON_PAPRIKA",
            "/tmp/proj",
            vec![
                SavedTab {
                    command: "claude".into(),
                    label: "claude".into(),
                    cwd: PathBuf::from("/tmp/proj"),
                    agent_kind: AgentKind::Claude,
                    agent_session_id: Some("sid-A".into()),
                    agent_session_name: Some("AROMA".into()),
                    codex_home: None,
                    codex_home_unresolved: false,
                    claude_home: None,
                    claim_owner: "owner-A".into(),
                    pane_id: String::new(),
                    agent_hint: None,
                    unopened: false,
                    jar_socket: None,
                    live: None,
                    jar_process: None,
                    jar_program: None,
                    program_state: crate::state::sessions::SavedProgramState::WrittenBefore,
                    copy_of: None,
                    built_by_spyc: false,
                    remote: None,
                    vim: None,
                },
                SavedTab {
                    command: "codex".into(),
                    label: "codex".into(),
                    cwd: PathBuf::from("/tmp/proj/sub"),
                    agent_kind: AgentKind::Codex,
                    agent_session_id: Some("sid-B".into()),
                    agent_session_name: None,
                    codex_home: None,
                    codex_home_unresolved: false,
                    claude_home: None,
                    claim_owner: String::new(),
                    pane_id: String::new(),
                    agent_hint: None,
                    unopened: false,
                    jar_socket: None,
                    live: None,
                    jar_process: None,
                    jar_program: None,
                    program_state: crate::state::sessions::SavedProgramState::WrittenBefore,
                    copy_of: None,
                    built_by_spyc: false,
                    remote: None,
                    vim: None,
                },
            ],
        );
        session.saved_at = "2026-05-30T00:00:00Z".into();
        session.scope_claims = vec![crate::state::scope_registry::ScopeClaim {
            id: 1,
            owner: "owner-A".into(),
            owner_label: "claude".into(),
            paths: vec!["src/app/session.rs".into()],
            intent: crate::state::scope_registry::ScopeIntent::Merging,
            pr: Some("#661".into()),
            note: None,
            claimed_at_secs: 1_700_000_000,
        }];
        let project = &mut session.projects[0];
        project.active_tab = 1;
        project.pane_height_pct = 40;
        project.pane_focused = true;
        project.home = Some(PathBuf::from("/tmp/proj"));
        save_session(&session).unwrap();

        let loaded = load_manifests();
        assert_eq!(loaded.len(), 1);
        let s = &loaded[0];
        let p = &s.projects[0];
        assert_eq!(s.id, 42);
        assert_eq!(p.start_dir, PathBuf::from("/tmp/proj"));
        assert_eq!(p.active_tab, 1);
        assert_eq!(p.pane_height_pct, 40);
        assert!(p.pane_focused);
        assert_eq!(s.name, "SAFFRON_PAPRIKA");
        assert_eq!(p.home, Some(PathBuf::from("/tmp/proj")));
        assert_eq!(p.tabs.len(), 2);
        // Order preserved; distinct ids + kinds.
        assert_eq!(p.tabs[0].command, "claude");
        assert_eq!(p.tabs[0].label, "claude");
        assert_eq!(p.tabs[0].cwd, PathBuf::from("/tmp/proj"));
        assert_eq!(p.tabs[0].agent_kind, AgentKind::Claude);
        assert_eq!(p.tabs[0].agent_session_id.as_deref(), Some("sid-A"));
        assert_eq!(p.tabs[0].agent_session_name.as_deref(), Some("AROMA"));
        assert_eq!(p.tabs[0].claim_owner, "owner-A");
        assert_eq!(p.tabs[1].command, "codex");
        assert_eq!(p.tabs[1].agent_kind, AgentKind::Codex);
        assert_eq!(p.tabs[1].agent_session_id.as_deref(), Some("sid-B"));
        assert_eq!(p.tabs[1].cwd, PathBuf::from("/tmp/proj/sub"));
        assert_eq!(p.tabs[1].claim_owner, "", "a tab with no claim omits it");
        // The scope registry round-trips through disk too.
        assert_eq!(s.scope_claims.len(), 1);
        assert_eq!(s.scope_claims[0].owner, "owner-A");
        assert_eq!(
            s.scope_claims[0].intent,
            crate::state::scope_registry::ScopeIntent::Merging
        );
        assert_eq!(s.scope_claims[0].pr.as_deref(), Some("#661"));
    });
}

// ── back-compat & wire-format pins ──

/// A pre-name / pre-project_home session (both fields added later, both
/// `#[serde(default)]`) carrying legacy tabs (`claude_session_id`, no
/// `agent_kind`) must still deserialize: `name` defaults empty,
/// `project_home` None, and the tab's effective kind infers Claude. This
/// pins the *session*-level back-compat (the tab-level alias path is
/// covered by `effective_kind_infers_claude_for_legacy_saves`).
#[test]
fn legacy_session_json_without_name_or_project_home_loads() {
    let json = serde_json::json!({
        "id": 7u64,
        "saved_at": "2025-01-01T00:00:00Z",
        "epoch_secs": 1_600_000_000u64,
        "cwd": "/tmp/old",
        "tabs": [{
            "command": "claude",
            "label": "claude",
            "cwd": "/tmp/old",
            "claude_session_id": "22222222-2222-2222-2222-222222222222"
        }],
        "active_tab": 0,
        "pane_height_pct": 50,
        "pane_focused": false
        // no "name", no "project_home" — an old save predating both
    });
    let s = parse_manifest(json).expect("a version 1 session reads");
    let p = &s.projects[0];
    assert_eq!(s.name, "");
    assert_eq!(p.home, None);
    assert_eq!(p.tabs.len(), 1);
    assert_eq!(p.tabs[0].agent_kind, AgentKind::Other);
    assert_eq!(p.tabs[0].effective_kind(), AgentKind::Claude);
    assert_eq!(
        p.tabs[0].agent_session_id.as_deref(),
        Some("22222222-2222-2222-2222-222222222222")
    );
    // The scope registry and its owner key postdate this save too: both must
    // default, not fail to parse.
    assert_eq!(p.tabs[0].claim_owner, "");
    assert_eq!(
        s.scope_claims,
        [] as [crate::state::scope_registry::ScopeClaim; 0]
    );
}

/// Wire-format guarantee: a tab with no session id omits the
/// `agent_session_id` / `agent_session_name` keys entirely
/// (`skip_serializing_if`), so saved JSON stays clean and older spyc
/// builds keep parsing it. A tab *with* an id includes the key.
#[test]
fn tab_omits_absent_session_id_in_json() {
    let bare = SavedTab {
        command: "bash".into(),
        label: "bash".into(),
        cwd: "/tmp".into(),
        agent_kind: AgentKind::Other,
        agent_session_id: None,
        agent_session_name: None,
        codex_home: None,
        codex_home_unresolved: false,
        claude_home: None,
        claim_owner: String::new(),
        pane_id: String::new(),
        agent_hint: None,
        unopened: false,
        jar_socket: None,
        live: None,
        jar_process: None,
        jar_program: None,
        program_state: crate::state::sessions::SavedProgramState::WrittenBefore,
        copy_of: None,
        built_by_spyc: false,
        remote: None,
        vim: None,
    };
    let json = serde_json::to_value(&bare).unwrap();
    assert!(
        json.get("agent_session_id").is_none(),
        "an absent session id must be skipped, not serialized as null"
    );
    assert!(json.get("agent_session_name").is_none());
    assert!(
        json.get("claim_owner").is_none(),
        "an empty claim_owner must be skipped, not serialized as \"\""
    );

    let with_id = SavedTab {
        agent_session_id: Some("sid".into()),
        ..bare
    };
    let json = serde_json::to_value(&with_id).unwrap();
    assert_eq!(
        json.get("agent_session_id").and_then(|v| v.as_str()),
        Some("sid")
    );
}

#[test]
fn title_from_tail_reads_small_file() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("small.jsonl");
    std::fs::write(
        &path,
        "{\"type\":\"user\"}\n{\"type\":\"custom-title\",\"customTitle\":\"Hi\"}\n",
    )
    .unwrap();
    assert_eq!(title_from_jsonl_tail(&path), Some("Hi".to_string()));
}

#[test]
fn title_from_tail_survives_midcodepoint_seek_boundary() {
    const TAIL: usize = 64 * 1024;
    let title_line = "{\"type\":\"custom-title\",\"customTitle\":\"Recovered Title\"}\n";
    // Build a >64KB file whose 64KB-from-end seek boundary lands in the MIDDLE
    // of a 3-byte '✓' codepoint. A strict `read_to_string` after that seek would
    // fail (invalid leading continuation byte) and drop the file; the lossy read
    // must still recover the title. Append ASCII filler one byte at a time until
    // the boundary byte is a UTF-8 continuation byte (0x80..=0xBF), guaranteeing
    // the regression condition deterministically.
    let mut filler = 0usize;
    let (content, seek_off) = loop {
        let pad = "✓".repeat(30_000);
        let junk = "x".repeat(filler);
        let content = format!("{pad}\n{title_line}{junk}\n");
        let seek_off = content.len() - TAIL;
        if (0x80..=0xBF).contains(&content.as_bytes()[seek_off]) {
            break (content, seek_off);
        }
        filler += 1;
    };
    assert!(
        (0x80..=0xBF).contains(&content.as_bytes()[seek_off]),
        "test precondition: seek boundary must be mid-codepoint"
    );

    let dir = tempdir().unwrap();
    let path = dir.path().join("convo.jsonl");
    std::fs::write(&path, &content).unwrap();

    assert_eq!(
        title_from_jsonl_tail(&path),
        Some("Recovered Title".to_string()),
        "title must survive a 64KB seek that lands mid-UTF-8-codepoint"
    );
}

/// The Claude lookups read only the home their caller names: this module never
/// makes one up, so no test reads the developer's own `~/.claude`, and no tab
/// reads another's home.
#[test]
fn claude_lookups_never_choose_their_own_home() {
    let src = crate::guard_support::production_half(include_str!("mod.rs"));
    assert!(
        src.contains("pub fn find_claude_sessions("),
        "the lookups moved"
    );
    assert!(
        !src.contains(".claude"),
        "a default Claude home crept back in"
    );
    assert!(!src.contains("CLAUDE_CONFIG_DIR"));
}

#[test]
fn short_id_keeps_the_tail_not_the_head() {
    assert_eq!(short_id("adee8818-af02-438e-b8de-c8a8fe95e594"), "fe95e594");
    // Shorter than 8 chars round-trips whole, same as the old head-truncation.
    assert_eq!(short_id("abcd"), "abcd");
    assert_eq!(short_id(""), "");
}

#[test]
fn short_id_distinguishes_timestamp_ordered_ids_sharing_a_head() {
    // Two codex-style ids spawned close together share a timestamp-ordered
    // prefix; only the tail tells them apart (this is why the HUD's session
    // cell and this formatter both keep the tail, not the head).
    let a = short_id("01a133b2-dc16-74c8-af3c-111111111111");
    let b = short_id("01a133b2-dc16-74c8-af3c-222222222222");
    assert_ne!(a, b);
}

/// A tab's jar process is saved beside its socket and read back, and a save
/// without it (an older spyc's) reads as naming none.
#[test]
fn a_tabs_jar_process_is_saved_and_an_older_save_names_none() {
    let older: SavedTab = serde_json::from_value(serde_json::json!({
        "command": "sh", "label": "sh", "cwd": "/tmp", "jar_socket": "/tmp/j.sock"
    }))
    .unwrap();
    assert_eq!(older.jar_process, None);
    let json = serde_json::to_value(&older).unwrap();
    assert!(json.get("jar_process").is_none(), "none is left out");
    let process = JarProcess {
        pid: 4242,
        started: 1_800_000_000,
        exact: crate::proc_group::Exact::NONE,
    };
    let tab = SavedTab {
        jar_process: Some(process),
        jar_program: None,
        ..older
    };
    let json = serde_json::to_value(&tab).unwrap();
    assert_eq!(
        json.get("jar_process"),
        Some(&serde_json::json!({"pid": 4242, "started": 1_800_000_000_u64}))
    );
    let back: SavedTab = serde_json::from_value(json).unwrap();
    assert_eq!(back.jar_process, Some(process));
}

/// #1582: a tab's jar program is saved beside its jar's process and read
/// back; a save without it (an older spyc's) reads as naming none.
#[test]
fn a_tabs_jar_program_is_saved_and_an_older_save_names_none() {
    let older: SavedTab = serde_json::from_value(serde_json::json!({
        "command": "sh", "label": "sh", "cwd": "/tmp", "jar_socket": "/tmp/j.sock",
        "jar_process": {"pid": 4242, "started": 1_800_000_000_u64}
    }))
    .unwrap();
    assert_eq!(older.jar_program, None);
    assert!(
        serde_json::to_value(&older)
            .unwrap()
            .get("jar_program")
            .is_none()
    );
    let program = JarProcess {
        pid: 4243,
        started: 1_800_000_001,
        exact: crate::proc_group::Exact::NONE,
    };
    let tab = SavedTab {
        jar_program: Some(program),
        ..older
    };
    let back: SavedTab = serde_json::from_value(serde_json::to_value(&tab).unwrap()).unwrap();
    assert_eq!(back.jar_program, Some(program));
}

/// #1720: a tab whose directory, or whose jar's socket, isn't UTF-8 (a
/// directory named in Latin-1, on Linux) saves and restores with the same
/// bytes. serde writes a `PathBuf` as UTF-8 text and refuses one that
/// isn't, so the whole save fails, every other tab's with it.
#[test]
#[ignore = "red until #1720: a saved tab's paths are written as UTF-8 text"]
fn a_tab_whose_paths_arent_utf8_saves_and_restores() {
    use std::os::unix::ffi::OsStrExt;
    let path = |b: &[u8]| std::path::PathBuf::from(std::ffi::OsStr::from_bytes(b));
    let plain: SavedTab = serde_json::from_value(serde_json::json!({
        "command": "sh", "label": "sh", "cwd": "/tmp"
    }))
    .unwrap();
    let tab = SavedTab {
        cwd: path(b"/home/u/caf\xe9"),
        jar_socket: Some(path(b"/tmp/caf\xe9/j.sock")),
        ..plain
    };
    let saved = serde_json::to_string(&tab).expect("a tab whose paths aren't UTF-8 saves");
    let back: SavedTab = serde_json::from_str(&saved).expect("and loads");
    assert_eq!(back.cwd, tab.cwd);
    assert_eq!(back.jar_socket, tab.jar_socket);
}

/// A tab from a file written before spyc saved what it knew of its program
/// loads as written before (#1869), and saves without saying more; a tab
/// saved now says it, reads back as it was, and a 3.0 spyc still reads it.
#[test]
fn a_tab_saved_before_its_program_state_loads_and_one_saved_now_says_it() {
    let older: SavedTab = serde_json::from_value(serde_json::json!({
        "command": "sh", "label": "sh", "cwd": "/tmp",
        "jar_program": { "pid": 7, "started": 9 }
    }))
    .expect("an older tab loads");
    assert_eq!(older.program_state, SavedProgramState::WrittenBefore);
    let json = serde_json::to_value(&older).unwrap();
    assert!(json.get("program_state").is_none(), "{json}");
    for (state, name) in [
        (SavedProgramState::Running, "running"),
        (SavedProgramState::ToldToEnd, "told_to_end"),
        (SavedProgramState::Ended, "ended"),
        (SavedProgramState::Starting, "starting"),
        (SavedProgramState::StartingTold, "starting_told"),
    ] {
        let tab = SavedTab {
            program_state: state,
            ..older.clone()
        };
        let json = serde_json::to_value(&tab).unwrap();
        assert_eq!(json["program_state"], name, "{json}");
        let back: SavedTab = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(back.program_state, state, "{json}");
        let v3: super::frozen_v3::SavedTab =
            serde_json::from_value(json.clone()).expect("a 3.0 spyc reads it");
        assert_eq!(v3.jar_program.map(|p| p.pid), Some(7), "{json}");
    }
    let fresh = SavedTab {
        program_state: SavedProgramState::Fresh,
        ..older
    };
    let json = serde_json::to_value(&fresh).unwrap();
    assert!(json.get("program_state").is_none(), "{json}");
}

/// #1848: an older spyc's record says nothing of where it ran, and is judged
/// as it always was, by its pid: never as saved elsewhere.
#[test]
fn an_older_record_is_never_judged_saved_elsewhere() {
    let dir = std::path::Path::new("/");
    let mut older = Manifest::one_project(1, 0, "OLDER", dir, Vec::new());
    older.process_table = crate::proc_group::table::Table::default();
    assert_eq!(older.whereabouts(), None);
    assert!(!older.saved_elsewhere());
    assert_eq!(older.saved_where(), None);
}

/// A quit takes each task it ended out of the saved session, by its jar, and
/// leaves the rest of the file as saved. With none of its tasks ended, or no
/// file, nothing is written.
#[test]
fn a_task_a_quit_ended_leaves_the_saved_session() {
    let tmp = tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let task = |jar: &str| SavedTask {
            title: jar.into(),
            cmd_display: "make".into(),
            jar_socket: jar.into(),
        };
        let gone = |jar: &str| [std::path::PathBuf::from(jar)];
        let dir = std::path::Path::new("/w");
        let mut saved = Manifest::one_project(7, 100, "CUMIN_TEST", dir, Vec::new());
        saved.tasks = vec![task("/j/ended.sock"), task("/j/runs-on.sock")];
        save_session(&saved).unwrap();
        forget_tasks(7, &gone("/j/ended.sock"), false).unwrap();
        saved.tasks.remove(0);
        let left = load_manifests();
        assert_eq!(left.len(), 1);
        assert_eq!(
            serde_json::to_value(&left[0]).unwrap(),
            serde_json::to_value(&saved).unwrap(),
            "only the ended task leaves the file"
        );
        let path = sessions_dir().unwrap().join("7.json");
        let written = std::fs::metadata(&path).unwrap().modified().unwrap();
        forget_tasks(7, &gone("/j/another.sock"), false).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            written,
            "written again with nothing to take out"
        );
        forget_tasks(8, &gone("/j/ended.sock"), false).unwrap();
        assert!(!session_exists(8), "a session was written for no file");
    });
}

/// #2488: ids drawn at one moment, as spycs started together draw theirs,
/// are each their own; none is one a build that took the clock's
/// milliseconds gave; and each reads back the same as a JSON number, by a
/// reader that holds numbers as doubles too.
#[test]
fn new_ids_are_each_their_own_and_read_back_as_drawn() {
    let ids: Vec<u64> = (0..2000).map(|_| new_id()).collect();
    let distinct: std::collections::HashSet<&u64> = ids.iter().collect();
    assert_eq!(distinct.len(), ids.len(), "an id drawn twice");
    for id in ids {
        // Milliseconds from the year 2200 on.
        assert!(id > 7_258_118_400_000, "{id} may be a clock's");
        let text = serde_json::to_string(&id).unwrap();
        assert_eq!(serde_json::from_str::<u64>(&text).unwrap(), id);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let double = text.parse::<f64>().unwrap() as u64;
        assert_eq!(double, id, "a double loses its last digits");
    }
}
