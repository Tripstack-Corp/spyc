//! `:copy-answer`: the last answer of the tab's agent, on the clipboard.
//!
//! The clipboard's helper is a script that writes `got` in the test's folder.

use super::slow_clipboard::{run, said, with_helper};
use super::transcript_mermaid::{CLAUDE_SID, agent_tab, claude_conversation, claude_user};
use super::*;
use serde_json::json;
use std::path::Path;
use std::time::Duration;

const HELPER: &str = "cat > got";
const CODEX_ID: &str = "019e8b21-9e7c-7553-a118-d1cdada7d1a6";
const TICK: Duration = Duration::from_millis(5);

/// A whole message of Claude's, whose id is `id`.
fn claude_said(id: &str, text: &str) -> serde_json::Value {
    json!({"parentUuid": null, "type": "assistant", "message": {"id": id,
           "stop_reason": "end_turn", "content": [{"type": "text", "text": text}]}})
}

fn ask(app: &mut App) {
    let effects = app.dispatch_command("copy-answer");
    run(app, effects);
}

/// Run `:copy-answer` to its end, and what is said then.
fn copy_answer(app: &mut App) -> String {
    ask(app);
    crate::patience::until("the copy to end", TICK, || {
        app.apply_clipboard_writes();
        !said(app).ends_with('\u{2026}')
    });
    said(app)
}

fn got(dir: &Path) -> Option<String> {
    std::fs::read_to_string(dir.join("got")).ok()
}

/// The Markdown Claude wrote, not the drawn screen, whichever half has the keys.
#[test]
fn the_last_answer_is_copied_as_claude_wrote_it() {
    for focus in [state::Focus::FileList, state::Focus::Pane] {
        with_helper(HELPER, |app, dir| {
            let text = "# Done\n\n- **one**\n- `two`";
            let records = [
                claude_said("msg-1", "older"),
                claude_user("more"),
                claude_said("msg-2", text),
            ];
            claude_conversation(app, dir, &records);
            app.state.active_project_mut().focus = focus;
            assert_eq!(copy_answer(app), "copied claude's last answer (4 lines)");
            assert_eq!(got(dir).as_deref(), Some(text));
        });
    }
}

#[test]
fn the_last_whole_answer_is_copied_while_codex_works() {
    with_helper(HELPER, |app, dir| {
        let home = dir.join("codex-home");
        let day = home.join("sessions/2026/12/18");
        std::fs::create_dir_all(&day).unwrap();
        let line = |kind: &str, payload: serde_json::Value| {
            let at = "2026-12-18T00:00:00.151Z";
            json!({"timestamp": at, "type": kind, "payload": payload}).to_string()
        };
        let message = json!({"type": "agent_message", "message": "one line"});
        let rollout = [
            line("session_meta", json!({"id": CODEX_ID, "cwd": dir})),
            line("event_msg", message),
            line("event_msg", json!({"type": "task_started"})),
        ];
        let name = format!("rollout-2026-12-18T00-00-00-{CODEX_ID}.jsonl");
        std::fs::write(day.join(name), rollout.join("\n") + "\n").unwrap();
        let info = agent_tab(app, dir, "codex");
        info.codex_home = Some(home);
        info.codex_session_id = Some(CODEX_ID.into());
        let want = "copied codex's last complete answer (1 line): it is still working";
        assert_eq!(copy_answer(app), want);
        assert_eq!(got(dir).as_deref(), Some("one line"));
    });
}

/// Every refusal says why in one line, and starts no helper.
#[test]
fn a_refusal_says_why_and_leaves_the_clipboard() {
    type Set = fn(&mut App, &Path);
    let cases: [(&str, Set); 6] = [
        ("no tab is open (^a c opens one)", |_, _| {}),
        ("no agent runs in this tab", |app, dir| {
            agent_tab(app, dir, "sh");
        }),
        ("zot: spyc can't read this agent's answers", |app, dir| {
            agent_tab(app, dir, "zot");
        }),
        (
            "can't copy an answer from studio: spyc reads agents' files only here",
            |app, dir| {
                let far = crate::pane::jar::remote::FarTab::new("tab", "studio", None);
                agent_tab(app, dir, "claude").far = Some(far);
            },
        ),
        (
            "claude: no transcript found for this session",
            |app, dir| {
                agent_tab(app, dir, "claude").claude_home = Some(dir.join("claude-home"));
            },
        ),
        ("claude has given no answer yet", |app, dir| {
            claude_conversation(app, dir, &[claude_user("a prompt")]);
        }),
    ];
    let mut wrong = Vec::new();
    for (want, set) in cases {
        with_helper(HELPER, |app, dir| {
            set(app, dir);
            let (said, got) = (copy_answer(app), got(dir));
            if said != want || got.is_some() {
                wrong.push(format!("{said:?} with {got:?}, not {want:?}"));
            }
        });
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Two tabs of claude's in one folder: the other's conversation is the only one
/// there. It is never this tab's, whether claude has told spyc of this tab's
/// or not.
#[test]
fn another_tabs_answer_is_never_copied() {
    let cases = [
        (
            Some("c1a0de00-0000-4000-8000-000000000002"),
            "claude: no transcript found for this session",
        ),
        (
            None,
            "claude hasn't told spyc which conversation this tab has: see :hooks",
        ),
    ];
    for (own, want) in cases {
        with_helper(HELPER, |app, dir| {
            claude_conversation(app, dir, &[claude_said("msg-1", "the other's")]);
            let sessions = dir.join("claude-home/sessions");
            std::fs::create_dir_all(&sessions).unwrap();
            let other = json!({"cwd": dir, "sessionId": CLAUDE_SID, "startedAt": 7000});
            std::fs::write(sessions.join("7.json"), other.to_string()).unwrap();
            let tabs = app.runtime.project_mut().pane_tabs.as_mut().unwrap();
            tabs.active_info_mut().live_session_id = own.map(str::to_owned);
            let said = copy_answer(app);
            assert_eq!((said.as_str(), got(dir)), (want, None));
        });
    }
}

/// After `/clear` or `/resume` Claude Code tells spyc of the conversation the
/// tab has now with its next prompt only, but its own record of its process has
/// it at once. A record of an earlier process that had the number says nothing.
#[test]
fn the_conversation_claude_runs_now_is_the_tabs() {
    const NOW: &str = "c1a0de00-0000-4000-8000-000000000002";
    let cases = [
        (
            true,
            Some(NOW),
            "copied claude's last answer (1 line)",
            Some("the new one's"),
        ),
        (
            true,
            Some("c1a0de00-0000-4000-8000-000000000003"),
            "claude: no transcript found for this session",
            None,
        ),
        (
            false,
            Some(NOW),
            "copied claude's last answer (1 line)",
            Some("the old one's"),
        ),
        (
            true,
            None,
            "copied claude's last answer (1 line)",
            Some("the old one's"),
        ),
    ];
    for (since_the_tab, record, want, copied) in cases {
        with_helper(HELPER, |app, dir| {
            claude_conversation(app, dir, &[claude_said("msg-1", "the old one's")]);
            let home = dir.join("claude-home");
            let slug = crate::state::sessions::project_slug(dir);
            let new = claude_said("msg-2", "the new one's").to_string();
            std::fs::write(
                home.join("projects")
                    .join(slug)
                    .join(format!("{NOW}.jsonl")),
                new,
            )
            .unwrap();
            let tabs = app.runtime.project().pane_tabs.as_ref().unwrap();
            let pid = tabs.active().process_id().unwrap();
            let start = tabs.active_info().agent_epoch_secs();
            let start = if since_the_tab { start } else { start - 3600 };
            if let Some(id) = record {
                let record = json!({"pid": pid, "cwd": dir, "sessionId": id,
                                    "startedAt": start * 1000});
                std::fs::create_dir_all(home.join("sessions")).unwrap();
                std::fs::write(
                    home.join(format!("sessions/{pid}.json")),
                    record.to_string(),
                )
                .unwrap();
            }
            let said = copy_answer(app);
            let got = got(dir);
            assert_eq!(
                (said.as_str(), got.as_deref()),
                (want, copied),
                "{record:?}"
            );
        });
    }
}

/// Over ssh the terminal is sent the text, which has a limit.
#[test]
fn an_answer_too_long_for_the_terminal_is_said_to_be() {
    with_helper(HELPER, |app, dir| {
        app.view.is_ssh = true;
        let long = "long ".repeat(30_000);
        claude_conversation(app, dir, &[claude_said("msg-1", &long)]);
        let said = copy_answer(app);
        assert!(said.contains("too large for OSC 52"), "{said}");
        assert_eq!(got(dir), None);
    });
}

/// What the user copies while the answer is read is newer than it.
#[test]
fn a_copy_made_while_the_answer_is_read_stays() {
    with_helper(HELPER, |app, dir| {
        claude_conversation(app, dir, &[claude_said("msg-1", "the answer")]);
        ask(app);
        assert_eq!(said(app), "reading claude's last answer\u{2026}");
        let newer = Effect::CopyToPagerClipboard {
            text: "newer".to_owned(),
            ok_msg: "yanked".to_owned(),
        };
        app.set_pager(PagerView::new_plain("a.txt", vec!["text".to_owned()]));
        run(app, vec![newer]);
        assert_eq!(app.flash_text(), None, "nothing is read any more");
        crate::patience::until("the read to end", TICK, || !app.runtime.cooking.any());
        crate::patience::until("the copy to end", TICK, || {
            app.apply_clipboard_writes();
            said(app) == "yanked"
        });
        app.apply_clipboard_writes();
        assert_eq!(said(app), "yanked");
        assert_eq!(got(dir).as_deref(), Some("newer"));
    });
}
