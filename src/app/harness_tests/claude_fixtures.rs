//! Recorded Claude Code sessions, `tests/fixtures/claude@<version>/`, through
//! the readers that show them: the transcript's metrics and its subagents' to
//! the strip's rows, each hook's payload to the dot, and the session file to
//! the transcript view. A shape Claude Code changes fails here once its new
//! version is recorded. `tests/fixtures/claude.md` says how that is done.

use std::path::{Path, PathBuf};

use super::agent_readiness::agent_app;
use super::jar_start::short_dir;
use super::*;
use crate::agent::claude_metrics::{Availability, Binding, Snapshot, stream, subagents};
use crate::agent::status_hook::{StatusHookEvent, read_payload};
use crate::config::{AgentHudMode, AgentHudResets};
use crate::mcp_cmd::{McpCommand, McpResponse};
use crate::pane::AgentActivity;
use crate::ui::agent_hud::{Attention, Hooks, HudView, Metrics, Reported, lines};
use crate::ui::theme::Theme;
use AgentActivity::{Blocked, Done, Waiting, Working};

/// What every recorded version has.
const SITUATIONS: [&str; 10] = [
    "approval",
    "background",
    "compaction",
    "fork",
    "interrupt",
    "plain",
    "queued",
    "resume",
    "subagent",
    "turns",
];
/// Where a fixture's Claude home and project were, once cleaned.
const HOME: &str = "/home/user/.claude/";
const PROJECT: &str = "/home/user/demo";
/// The strip's `tools` and `agents` rows with none of either.
const NO_TOOLS: &str = "0 calls 0 failed ◌ none";
const NO_AGENTS: &str = "0 background 0 hooks ✓ mcp --";

/// One situation as recorded, its files' text in memory.
#[derive(Clone)]
pub(super) struct Recorded {
    pub(super) hooks: String,
    /// Each file under the Claude home, by its path from there.
    pub(super) files: Vec<(PathBuf, String)>,
}

/// The recorded versions, oldest first by name.
fn versions() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut found: Vec<PathBuf> = std::fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            let name = path.file_name().unwrap().to_string_lossy();
            name.starts_with("claude@")
        })
        .collect();
    found.sort();
    assert!(!found.is_empty(), "no tests/fixtures/claude@<version>");
    found
}

/// `check` on `situation` of every recorded version.
pub(super) fn each(situation: &str, mut check: impl FnMut(&Recorded)) {
    for version in versions() {
        println!("{} {situation}", version.display());
        check(&Recorded::load(&version.join(situation)));
    }
}

fn text(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The session id of a session file, from its first record.
pub(super) fn session_of(jsonl: &str) -> String {
    let first: serde_json::Value = serde_json::from_str(jsonl.lines().next().unwrap()).unwrap();
    first["sessionId"].as_str().expect("a sessionId").to_owned()
}

impl Recorded {
    fn load(dir: &Path) -> Self {
        let hooks = text(&dir.join("hooks.jsonl"));
        let first: serde_json::Value = serde_json::from_str(hooks.lines().next().unwrap()).unwrap();
        // Where Claude Code says the session file is.
        let transcript = first["transcript_path"].as_str().unwrap();
        let transcript = PathBuf::from(transcript.strip_prefix(HOME).unwrap());
        let mut files = vec![(transcript.clone(), text(&dir.join("session.jsonl")))];
        if dir.join("parent.jsonl").exists() {
            let parent = text(&dir.join("parent.jsonl"));
            let name = format!("{}.jsonl", session_of(&parent));
            files.push((transcript.with_file_name(name), parent));
        }
        for entry in std::fs::read_dir(dir.join("subagents"))
            .into_iter()
            .flatten()
        {
            let path = entry.unwrap().path();
            let to = transcript.with_extension("").join("subagents");
            files.push((to.join(path.file_name().unwrap()), text(&path)));
        }
        Self { hooks, files }
    }

    /// The same with the key `from` called `to`, in every file.
    pub(super) fn renamed(&self, from: &str, to: &str) -> Self {
        let rename = |text: &str| text.replace(&format!("\"{from}\":"), &format!("\"{to}\":"));
        let renamed = Self {
            hooks: rename(&self.hooks),
            files: self
                .files
                .iter()
                .map(|(path, text)| (path.clone(), rename(text)))
                .collect(),
        };
        let whole = |r: &Self| r.files.iter().map(|f| f.1.len()).sum::<usize>() + r.hooks.len();
        assert_ne!(whole(self), whole(&renamed), "no {from} in the fixture");
        renamed
    }

    fn write(&self, home: &Path) {
        for (path, text) in &self.files {
            let path = home.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
    }

    /// What the strip's readers make of it, as its collector joins them.
    fn snapshot(&self) -> Snapshot {
        let home = tempfile::tempdir().unwrap();
        self.write(home.path());
        let transcript = home.path().join(&self.files[0].0);
        let binding = Binding {
            pane_id: "pane".into(),
            session_id: transcript
                .file_stem()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            claude_home: home.path().to_path_buf(),
            generation: 1,
        };
        let update = stream::Reader::new(binding, transcript.clone()).refresh();
        assert_eq!(update.availability, Availability::Available);
        let mut snapshot = update.snapshot;
        snapshot.subagents = subagents::Reader::new(home.path(), &transcript).refresh();
        snapshot
    }

    /// The strip's three rows of the agent's own metrics, one space between
    /// words.
    fn strip(&self) -> Vec<String> {
        let snapshot = self.snapshot();
        let view = HudView {
            session: None,
            dot: None,
            attention: Attention::Unknown,
            note: None,
            repository: None,
            branch: None,
            elapsed_secs: None,
            metrics: Metrics::Claude {
                snapshot: Some(&snapshot),
                tail_only: false,
                reported: Reported::default(),
            },
            availability: Some(Availability::Available),
            now: None,
            local_tz: None,
            resets: AgentHudResets::default(),
            hooks: Hooks::Reported,
            mcp_connections: 0,
            introduce: false,
        };
        lines(&view, AgentHudMode::Full, 200, &Theme::default())
            .iter()
            .map(|line| {
                let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
                text.split_whitespace().collect::<Vec<_>>().join(" ")
            })
            .collect()
    }

    /// The strip [`Self::strip`] should read, with `compactions`, `tools` and
    /// `agents` as the situation has them. The stand-in model counts its
    /// requests in what each reply takes, so the output is added up here: each
    /// message once, by its last record.
    fn expected(&self, compactions: u32, tools: &str, agents: &str) -> [String; 3] {
        let mut output = std::collections::HashMap::new();
        for line in self.files[0].1.lines() {
            let record: serde_json::Value = serde_json::from_str(line).unwrap();
            if record["type"] == "assistant" {
                let message = &record["message"];
                let id = message["id"].as_str().unwrap().to_owned();
                output.insert(id, message["usage"]["output_tokens"].as_u64().unwrap());
            }
        }
        let output: u64 = output.values().sum();
        [
            format!("│ context 3.2k out {output} hit 93% compacted {compactions}"),
            format!("│ tools {tools}"),
            format!("│ agents {agents}"),
        ]
    }

    /// The dot after each hook, reported as spyc's own hook would have, and
    /// what the tab then waits on.
    fn dots(&self) -> Vec<(AgentActivity, Option<String>)> {
        let settings = crate::mcp::merged_status_hooks_json(None, "spyc").unwrap();
        let settings: serde_json::Value = serde_json::from_str(&settings).unwrap();
        let tmp = short_dir();
        crate::state::with_state_root(tmp.path(), || {
            let mut app = agent_app(&tmp, tmp.path(), "claude");
            self.hooks
                .lines()
                .map(|line| {
                    let configured = configured_state(&settings, line);
                    let payload = read_payload(line.as_bytes()).expect("a payload");
                    let state = crate::mcp::effective_report_state(&configured, &payload);
                    let response = app.execute_mcp_command(McpCommand::ReportStatus {
                        pane_id: None,
                        pane: None,
                        status: state.into(),
                        ttl_ms: None,
                        note: None,
                        session_id: crate::mcp::session_id_from_hook_payload(&payload),
                        claude_home: None,
                        claude_credential: None,
                        hook_event: StatusHookEvent::from_payload(&payload),
                    });
                    assert!(matches!(response, McpResponse::Ok { .. }), "{response:?}");
                    let tab = |app: &App| {
                        let tabs = app.runtime.project().pane_tabs.as_ref().unwrap();
                        let info = tabs.active_info();
                        (info.activity, info.reported.clone().unwrap())
                    };
                    let at = tab(&app).1.at;
                    app.settle_agent_activity(at, &mut RunCtx::for_test());
                    let (activity, reported) = tab(&app);
                    let on = reported
                        .note
                        .clone()
                        .or_else(|| reported.blocked_on.clone());
                    (activity, on)
                })
                .collect()
        })
    }

    /// The transcript view's lines, blank ones left out.
    fn view(&self) -> Vec<String> {
        let home = tempfile::tempdir().unwrap();
        self.write(home.path());
        let session = session_of(&self.files[0].1);
        let path =
            crate::state::claude_transcript::resolve_active_jsonl(crate::agent::TranscriptQuery {
                cwd: Path::new(PROJECT),
                spawn_epoch_secs: 0,
                command: "claude",
                session_id: Some(&session),
                codex_home: None,
                claude_home: Some(home.path()),
            })
            .expect("the session's file, under its project's folder");
        crate::state::claude_transcript::render_transcript_doc(
            &path,
            &Theme::default(),
            None,
            true,
            &jiff::tz::TimeZone::UTC,
        )
        .lines
        .iter()
        .map(|line| line.spans.iter().map(|s| s.content.as_ref()).collect())
        .filter(|line: &String| !line.trim().is_empty())
        .collect()
    }

    /// The subagent situation while the helper's first call still ran: its
    /// file up to that call, and its metadata before it had finished.
    fn helper_at_work(mut self) -> Self {
        for (path, text) in &mut self.files {
            let name = path.to_string_lossy();
            if name.ends_with(".meta.json") {
                *text = text.replace(",\"finished\":true", "");
            } else if name.contains("/subagents/") {
                let call = text.find("\"tool_use\"").expect("the helper's call");
                let end = call + text[call..].find('\n').unwrap() + 1;
                text.truncate(end);
            }
        }
        self
    }
}

/// The state the hook spyc installs for `line`'s event reports.
pub(super) fn configured_state(settings: &serde_json::Value, line: &str) -> String {
    let payload: serde_json::Value = serde_json::from_str(line).unwrap();
    let event = payload["hook_event_name"].as_str().unwrap_or_default();
    let tool = payload["tool_name"].as_str().unwrap_or_default();
    settings["hooks"][event]
        .as_array()
        .into_iter()
        .flatten()
        .find(|group| {
            let matcher = group["matcher"].as_str().unwrap();
            matcher.is_empty() || matcher.split('|').any(|name| name == tool)
        })
        .and_then(|group| group["hooks"][0]["command"].as_str())
        .and_then(|command| command.split("--report-status ").nth(1))
        .and_then(|rest| rest.split(' ').next())
        .unwrap_or_else(|| panic!("spyc installs no hook for {event} {tool}"))
        .to_owned()
}

fn plain(states: &[AgentActivity]) -> Vec<(AgentActivity, Option<String>)> {
    states.iter().map(|state| (*state, None)).collect()
}

/// `lines` has each of `wanted`, in that order.
fn in_order(lines: &[String], wanted: &[&str]) {
    let mut rest = lines.iter();
    for want in wanted {
        assert!(
            rest.any(|line| line.contains(want)),
            "no {want:?} in its place in {lines:#?}"
        );
    }
}

#[test]
fn every_version_has_every_situation() {
    for version in versions() {
        let mut found: Vec<String> = std::fs::read_dir(&version)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        found.sort();
        assert_eq!(found, SITUATIONS, "{}", version.display());
    }
}

#[test]
fn a_plain_turn() {
    each("plain", |r| {
        assert_eq!(r.strip()[1..], r.expected(0, NO_TOOLS, NO_AGENTS));
        assert_eq!(r.dots(), plain(&[Working, Done]));
        in_order(&r.view(), &["Say hello to the garden.", "Hello, garden."]);
    });
}

#[test]
fn several_turns() {
    each("turns", |r| {
        assert_eq!(r.strip()[1..], r.expected(0, NO_TOOLS, NO_AGENTS));
        assert_eq!(
            r.dots(),
            plain(&[Working, Done, Working, Done, Working, Done])
        );
        in_order(
            &r.view(),
            &[
                "the sky",
                "Blue.",
                "the grass",
                "Green.",
                "the sand",
                "Yellow.",
            ],
        );
    });
}

#[test]
fn a_resumed_session() {
    each("resume", |r| {
        assert_eq!(r.strip()[1..], r.expected(0, NO_TOOLS, NO_AGENTS));
        assert_eq!(r.dots(), plain(&[Working, Done, Working, Done]));
        in_order(
            &r.view(),
            &["the garden", "Hello, garden.", "the sky", "Blue."],
        );
    });
}

/// A fork's file has its parent's messages under its own session id, so they
/// count in its strip and show in its view. The parent's doesn't change.
#[test]
fn a_forked_session() {
    each("fork", |r| {
        assert_eq!(r.strip()[1..], r.expected(0, NO_TOOLS, NO_AGENTS));
        assert_eq!(r.dots(), plain(&[Working, Done]));
        in_order(
            &r.view(),
            &[
                "the garden",
                "Hello, garden.",
                "the sky",
                "Blue.",
                "the grass",
                "Green.",
            ],
        );
        assert_ne!(session_of(&r.files[0].1), session_of(&r.files[1].1));
        assert!(!r.files[1].1.contains("the grass"));
    });
}

/// Claude Code runs no hook when a turn is interrupted, so by the hooks alone
/// the dot stays as the prompt left it.
#[test]
fn an_interrupted_turn() {
    each("interrupt", |r| {
        assert_eq!(r.strip()[1..], r.expected(0, NO_TOOLS, NO_AGENTS));
        assert_eq!(r.dots(), plain(&[Working]));
        in_order(&r.view(), &["Count the clouds slowly.", "One cloud,"]);
    });
}

/// A call allowed, then one refused. Claude Code runs no hook after a refusal,
/// so by the hooks alone the dot stays as the request left it.
#[test]
fn a_tool_approval_given_and_refused() {
    each("approval", |r| {
        assert_eq!(
            r.strip()[1..],
            r.expected(
                0,
                "2 calls ✗ 1 failed ◌ none ✓ Bash 1 · Write 1 ✗1",
                NO_AGENTS
            )
        );
        assert_eq!(
            r.dots(),
            [
                (Working, None),
                (Blocked, Some("Bash".to_owned())),
                (Done, None),
                (Working, None),
                (Blocked, Some("Write".to_owned())),
            ]
        );
        in_order(
            &r.view(),
            &[
                "Make the pear file.",
                "Make the pear file",
                "Done.",
                "Make the plum file.",
                "plum.txt",
            ],
        );
    });
}

#[test]
fn a_background_command() {
    each("background", |r| {
        assert_eq!(
            r.strip()[1..],
            r.expected(
                0,
                "1 calls 0 failed ◌ none ✓ Bash 1",
                "0 background 1 hooks ✓ mcp --"
            )
        );
        assert_eq!(
            r.dots(),
            [
                (Working, None),
                (Waiting, Some("1 shell".to_owned())),
                (Working, None),
                (Done, None),
            ]
        );
        in_order(
            &r.view(),
            &[
                "Start the slow job.",
                "Run the slow job",
                "The slow job is running.",
            ],
        );
    });
}

#[test]
fn a_subagent() {
    each("subagent", |r| {
        assert_eq!(
            r.strip()[1..],
            r.expected(
                0,
                "1 calls 0 failed ◌ none ✓ Agent 1",
                "1 background 0 hooks ✓ mcp -- general-purpose · done"
            )
        );
        assert_eq!(
            r.clone().helper_at_work().strip()[3],
            "│ agents 1 background 0 hooks ✓ mcp -- general-purpose · Read"
        );
        assert_eq!(
            r.dots(),
            [
                (Working, None),
                (Waiting, Some("1 helper".to_owned())),
                (Working, None),
                (Done, None),
            ]
        );
        let view = r.view();
        in_order(
            &view,
            &["Ask a helper", "Read the notes", "The helper is reading."],
        );
        // Its own conversation is its file's, not the session's.
        assert!(!view.iter().any(|line| line.contains("three apples")));
    });
}

/// The queued prompt's hook runs as it is queued, before the first turn's
/// `Stop`, and no other runs as its turn starts: by the hooks alone the dot
/// reads done while that turn works. The session file mends it
/// (`claude_dots`).
#[test]
fn a_queued_prompt() {
    each("queued", |r| {
        assert_eq!(r.strip()[1..], r.expected(0, NO_TOOLS, NO_AGENTS));
        assert_eq!(r.dots(), plain(&[Working, Working, Done, Done]));
        in_order(
            &r.view(),
            &[
                "Tell a long story.",
                "Once there was a pear.",
                "the sky",
                "Blue.",
            ],
        );
    });
}

#[test]
fn a_compaction() {
    each("compaction", |r| {
        assert_eq!(r.strip()[1..], r.expected(1, NO_TOOLS, NO_AGENTS));
        let compaction = r.snapshot().compaction.unwrap().value;
        assert_eq!(compaction.trigger.as_deref(), Some("manual"));
        assert!(compaction.pre_tokens.is_some_and(|tokens| tokens > 0));
        assert_eq!(
            r.dots(),
            plain(&[Working, Done, Working, Done, Working, Done])
        );
        in_order(&r.view(), &["Blue.", "Green.", "the sand", "Yellow."]);
    });
}

/// Each field a reader takes, called something else as a new Claude Code
/// might, changes what that reader makes of a recording: so a test above fails
/// on it. A field that changes nothing here is one the fixtures don't guard.
#[test]
fn a_renamed_field_changes_what_is_read() {
    let fields = |names: &str| -> Vec<String> { names.split(' ').map(str::to_owned).collect() };
    let mut unseen = Vec::new();
    let mut check = |reader: &str,
                     situation: &str,
                     names: &str,
                     same: &dyn Fn(&Recorded, &Recorded) -> bool| {
        each(situation, |r| {
            for name in fields(names) {
                let renamed = r.renamed(&name, &format!("{name}New"));
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| same(r, &renamed)))
                    .unwrap_or(false)
                {
                    unseen.push(format!("{reader}: {name} ({situation})"));
                }
            }
        });
    };
    let strip = |a: &Recorded, b: &Recorded| a.snapshot() == b.snapshot();
    check(
        "the metrics",
        "background",
        "type sessionId timestamp message id model usage input_tokens \
         cache_creation_input_tokens cache_read_input_tokens output_tokens content name \
         input run_in_background tool_use_id effort permissionMode",
        &strip,
    );
    check(
        "the metrics",
        "approval",
        "is_error promptId text",
        &strip,
    );
    // Up to where the first call starts: its result says the same later on.
    let started = |r: &Recorded| {
        let mut r = r.clone();
        let file = &mut r.files[0].1;
        let at = file.find("\"call-started\"").expect("a call that starts");
        let end = file[at..].find('\n').expect("a whole line");
        file.truncate(at + end + 1);
        r.snapshot()
    };
    check("a call's start", "approval", "toolUseId", &|a, b| {
        started(a) == started(b)
    });
    let payloads = |r: &Recorded| -> Vec<_> {
        let lines = r.hooks.lines();
        lines.map(|line| read_payload(line.as_bytes())).collect()
    };
    check("a question's call", "approval", "tool_input", &|a, b| {
        payloads(a) == payloads(b)
    });
    check("the metrics", "plain", "turnPromptId", &strip);
    check(
        "the metrics",
        "compaction",
        "subtype compactMetadata trigger preTokens",
        &strip,
    );
    let helper = |a: &Recorded, b: &Recorded| {
        // The metadata's last write dates nothing while the helper works.
        a.clone().helper_at_work().snapshot().subagents
            == b.clone().helper_at_work().snapshot().subagents
    };
    check(
        "the subagents",
        "subagent",
        "agentType toolUseId isSidechain timestamp message name",
        &helper,
    );
    let ended = |a: &Recorded, b: &Recorded| {
        a.snapshot().subagents[0].ended.is_some() == b.snapshot().subagents[0].ended.is_some()
    };
    check("the subagents", "subagent", "finished", &ended);
    let dots = |a: &Recorded, b: &Recorded| a.dots() == b.dots();
    check(
        "the hooks",
        "background",
        "hook_event_name background_tasks type",
        &dots,
    );
    check("the hooks", "approval", "tool_name", &dots);
    let view = |a: &Recorded, b: &Recorded| a.view() == b.view();
    check(
        "the view",
        "approval",
        "type message content text name input description file_path timestamp",
        &view,
    );
    assert!(unseen.is_empty(), "read the same without: {unseen:#?}");
}
