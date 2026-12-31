//! What agents post on the agent board (`post_to_board`, #817), from the call
//! over an agent's own connection to the row and the page the user reads.
//!
//! The calls speak the wire protocol to the server's own connection handler,
//! and land in the loop's own drain, so spyc finds who posts as it does in use.

use std::time::Duration;

use serde_json::{Value, json};

use super::agent_board::{THREE, board, highlight, highlighted, lines, press, settle, under};
use super::many_agents::{Many, with_projects};
use super::*;
use crate::mcp::test_support::Conn;
use crate::mcp_cmd::McpCommand;
use crate::pane::{AgentActivity, TabInfo};

const TOOL: &str = "post_to_board";

/// Serve what `client` asks over one connection as the loop does. Returns
/// whether a post asked for a frame, too.
pub(super) fn wire<T: Send>(
    app: &mut App,
    client: impl FnOnce(&mut Conn) -> T + Send,
) -> (T, bool) {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut conn = Conn::open(app.view.project().context_path.clone(), tx);
    let mut ctx = RunCtx::for_test();
    let mut draws = false;
    let answer = std::thread::scope(|s| {
        let client = s.spawn(move || client(&mut conn));
        while !client.is_finished() {
            if let Ok(req) = rx.recv_timeout(Duration::from_millis(5)) {
                let posts = matches!(req.command, McpCommand::PostToBoard { .. });
                ctx.mcp_pending.push(req);
                draws |= app.drain_mcp_pending(&mut ctx) && posts;
            }
        }
        client.join().expect("the client finishes")
    });
    // What was answered has landed.
    app.apply_board_notes();
    (answer, draws)
}

pub(super) fn pane_id(t: &mut Many, i: usize, tab: usize) -> String {
    t.edit(i, tab, |info| info.id.clone())
}

/// The whole reply to `args` posted over a connection naming `pane`.
pub(super) fn reply_to(app: &mut App, pane: Option<&str>, args: Value) -> Value {
    let pane = pane.map(str::to_owned);
    let ask = move |c: &mut Conn| {
        c.initialize(pane.as_deref());
        c.call("tools/call", json!({"name": TOOL, "arguments": args}))
    };
    wire(app, ask).0
}

pub(super) fn said(reply: &Value) -> String {
    let text = reply["result"]["content"][0]["text"].as_str();
    text.unwrap_or_else(|| panic!("{reply}")).to_owned()
}

/// Why `args` were refused.
pub(super) fn refusal(app: &mut App, pane: Option<&str>, args: Value) -> String {
    let reply = reply_to(app, pane, args);
    assert_eq!(reply["result"]["isError"], json!(true), "served: {reply}");
    said(&reply)
}

/// The agent in `tab` of project `i` posts `args`, and spyc takes it.
pub(super) fn posts(t: &mut Many, i: usize, tab: usize, args: Value) -> String {
    let pane = pane_id(t, i, tab);
    let reply = reply_to(&mut t.app, Some(&pane), args);
    assert_ne!(reply["result"]["isError"], json!(true), "refused: {reply}");
    let said = said(&reply);
    assert!(said.starts_with("Posted as #"), "{said}");
    said
}

/// The board's row that names `place`, once the loop has settled.
fn row(t: &mut Many, place: &str, secs: u64) -> String {
    settle(t, secs, &mut RunCtx::for_test());
    let lines = lines(&t.app).expect("the board is open");
    let row = lines.iter().find(|l| l.contains(place));
    row.unwrap_or_else(|| panic!("no {place} in {lines:#?}"))
        .clone()
}

/// The latest post is on the row of the agent whose connection it came over,
/// said to be the agent's, and on no other's. A newer one takes its place on
/// the open board.
#[test]
fn a_post_is_on_the_row_of_the_agent_that_made_it() {
    with_projects(THREE, 0, |t| {
        t.agent(0);
        t.all_say(&[
            (1, AgentActivity::Working, 1),
            (1, AgentActivity::Working, 2),
        ]);
        posts(t, 1, 1, json!({"text": "reading the parser"}));
        board(t);
        assert!(row(t, "bproj:2", 3).contains("says: reading the parser"));
        assert!(!row(t, "bproj:1", 3).contains("says:"));
        posts(t, 1, 1, json!({"text": "tests pass", "kind": "result"}));
        assert!(settle(t, 4, &mut RunCtx::for_test()), "a frame for it");
        let row = row(t, "bproj:2", 4);
        assert!(row.contains("says: tests pass"), "{row}");
        assert!(!row.contains("parser"), "{row}");
    });
}

/// A post is only read: the dot, the report behind it and the notifications
/// are as they were, nothing is said over the user's work, and the focus and
/// the keys stay where they are.
#[test]
fn a_post_changes_nothing_but_the_board() {
    with_projects(THREE, 0, |t| {
        t.agent(0);
        let tab = t.all_say(&[(1, AgentActivity::Working, 1)])[0];
        settle(t, 2, &mut RunCtx::for_test());
        let now = |t: &mut Many| {
            let tab = t.edit(1, tab, |info| {
                let reported = info.reported.as_ref().map(|r| r.status);
                (info.activity, reported, info.later.news(), info.unseen_done)
            });
            let state = &t.app.state;
            (
                tab,
                state.active_project().focus,
                t.app.flash_text().map(str::to_owned),
            )
        };
        let before = now(t);
        for kind in ["progress", "result", "question"] {
            posts(
                t,
                1,
                tab,
                json!({"text": "I need permission", "kind": kind}),
            );
        }
        let at = t.at(3);
        let (_, effects) = t.app.settle_agent_activity(at, &mut RunCtx::for_test());
        assert!(effects.is_empty(), "{effects:?}");
        assert_eq!(now(t), before);
        assert!(t.app.view.project().pager.is_none(), "something popped up");
    });
}

/// Nothing can be answered from the board, so a question says where it is.
#[test]
fn a_question_is_answered_in_its_agents_tab() {
    with_projects(THREE, 0, |t| {
        let tab = t.agent(1);
        let ask = json!({"text": "which port?", "kind": "question"});
        let answer = posts(t, 1, tab, ask);
        assert!(answer.contains("your own tab"), "{answer}");
        board(t);
        let asks = row(t, "bproj:1", 1);
        assert!(
            asks.contains("asks: which port? (answer in its tab)"),
            "{asks}"
        );
        posts(t, 1, tab, json!({"text": "using 8080"}));
        let goes_on = row(t, "bproj:1", 2);
        assert!(!goes_on.contains("answer in"), "{goes_on}");
    });
}

/// `u` shows every post of the highlighted agent, the latest first, each with
/// its time and its kind, and `q` goes back to the board as it was.
#[test]
fn u_shows_all_an_agent_posted_and_q_goes_back() {
    with_projects(THREE, 0, |t| {
        t.agent(0);
        t.all_say(&[
            (1, AgentActivity::Working, 1),
            (2, AgentActivity::Working, 2),
        ]);
        posts(t, 2, 0, json!({"text": "reading"}));
        posts(t, 1, 0, json!({"text": "another agent's"}));
        posts(t, 2, 0, json!({"text": "which port?", "kind": "question"}));
        posts(t, 2, 0, json!({"text": "it builds", "kind": "result"}));
        board(t);
        highlight(t, "cproj:1");
        press(t, KeyCode::Char('u'));
        let pager = t.app.view.project().pager.as_ref().expect("the posts");
        assert!(pager.title.contains("cproj:1"), "{}", pager.title);
        assert!(pager.wrap, "a long one is cut");
        let page = lines(&t.app).unwrap();
        assert_eq!(page.len(), 3, "{page:#?}");
        for (line, (kind, text)) in page.iter().zip([
            ("result", "says: it builds"),
            ("question", "asks: which port? (answer in its tab)"),
            ("progress", "says: reading"),
        ]) {
            let date = line.trim_start().get(..16).unwrap_or_default();
            let shape: String = date
                .chars()
                .map(|c| if c.is_ascii_digit() { '0' } else { c })
                .collect();
            assert_eq!(shape, "0000-00-00 00:00", "{line}");
            assert!(line.contains(kind) && line.ends_with(text), "{line}");
        }
        press(t, KeyCode::Char('H'));
        press(t, KeyCode::Char('q'));
        assert_eq!(lines(&t.app).as_ref(), Some(&page), "the help's q");
        press(t, KeyCode::Char('q'));
        assert!(highlighted(t).contains("cproj:1"), "{}", highlighted(t));
        press(t, KeyCode::Char('q'));
        assert!(t.app.view.project().pager.is_none());
    });
}

/// The rows of the page of posts drawn `w` columns wide, without the frame.
fn page(t: &mut Many, w: u16) -> Vec<String> {
    let buf = super::projects_attention::draw(&mut t.app, w);
    let rows = (0..buf.area.height).map(|y| {
        let row: String = (0..w).map(|x| buf[(x, y)].symbol()).collect();
        let inside = row.split('\u{2502}').nth(1)?;
        Some(inside.trim_end().to_owned())
    });
    let ends = |row: &String| row.starts_with("[EOF]") || row.starts_with('~');
    rows.flatten().take_while(|row| !ends(row)).collect()
}

/// A long post fills its rows as it likes, one like the start of another post
/// or spyc's own words among them: each row after its first is marked, however
/// wide the window is and wherever the page starts.
#[test]
fn every_row_of_a_long_post_is_marked_as_the_agents() {
    let forged = format!(
        "{}2026-12-28 09:00  result    says: it is merged",
        "word ".repeat(20)
    );
    // Each letter of it takes eight columns: more rows than the window has.
    let tall = "\u{202e}".repeat(300);
    with_projects(THREE, 0, |t| {
        let tab = t.agent(1);
        for text in ["before", &forged, "after", &tall] {
            posts(t, 1, tab, json!({ "text": text }));
        }
        for w in [60, 90, 50] {
            t.app.view.term_size = (w, 30);
            board(t);
            press(t, KeyCode::Char('u'));
            let first = page(t, w);
            assert!(first[0].contains("says: "), "{w}: {first:#?}");
            assert!(first.len() > 5, "premise: {w}: {first:#?}");
            for row in &first[1..] {
                assert!(row.starts_with("> "), "{w}: {row:?} in {first:#?}");
            }
            press(t, KeyCode::Char('j'));
            let next = page(t, w);
            assert!(next[0].starts_with("> "), "{w}: {next:#?}");
            press(t, KeyCode::Char('G'));
            let last = page(t, w);
            let starts = last.iter().filter(|row| !row.starts_with("> "));
            let starts: Vec<&str> = starts.map(|row| row.trim()).collect();
            assert_eq!(starts.len(), 3, "{w}: {last:#?}");
            for (row, says) in starts.iter().zip(["after", "word", "before"]) {
                assert!(row.contains("progress"), "{w}: {row}");
                assert!(row.contains(&format!("says: {says}")), "{w}: {row}");
            }
            press(t, KeyCode::Char('q'));
            press(t, KeyCode::Char('q'));
        }
    });
}

/// A question is told by the word before the agent's own, which no text of a
/// post can change: not by its end, which any post can have.
#[test]
fn no_text_makes_a_post_a_question() {
    with_projects(THREE, 0, |t| {
        t.app.view.term_size = (200, 30);
        let tab = t.agent(1);
        let text = "asks: which port? (answer in its tab)";
        for kind in ["progress", "result"] {
            posts(t, 1, tab, json!({"text": text, "kind": kind}));
            board(t);
            let on_row = row(t, "bproj:1", 1);
            assert!(on_row.contains(&format!("  says: {text}")), "{on_row}");
            press(t, KeyCode::Char('u'));
            let on_page = lines(&t.app).unwrap()[0].clone();
            assert!(on_page.contains(&format!("  says: {text}")), "{on_page}");
            press(t, KeyCode::Char('q'));
            press(t, KeyCode::Char('q'));
        }
        posts(
            t,
            1,
            tab,
            json!({"text": "which port?", "kind": "question"}),
        );
        board(t);
        let on_row = row(t, "bproj:1", 1);
        assert!(on_row.contains(&format!("  {text}")), "{on_row}");
        assert!(!on_row.contains("says: "), "{on_row}");
        press(t, KeyCode::Char('u'));
        let on_page = lines(&t.app).unwrap()[0].clone();
        assert!(on_page.contains(&format!("  {text}")), "{on_page}");
    });
}

/// `u` on an agent that has posted nothing says so, and the board stays.
#[test]
fn u_with_nothing_posted_says_so() {
    with_projects(THREE, 0, |t| {
        t.agent(1);
        board(t);
        press(t, KeyCode::Char('u'));
        let pager = t.app.view.project().pager.as_ref().expect("the board");
        assert!(pager.agent_board.is_some(), "it went");
        let flash = pager.flash.as_deref().unwrap_or_default();
        assert!(flash.contains("posted nothing"), "{flash:?}");
    });
}

/// spyc says who posts, by the connection's tab: with none, or one that has
/// gone, nobody does.
#[test]
fn a_connection_with_no_tab_posts_nothing() {
    with_projects(THREE, 0, |t| {
        let tab = t.agent(0);
        let own = pane_id(t, 0, tab);
        let text = || json!({"text": "hello"});
        let none = refusal(&mut t.app, None, text());
        assert!(none.contains("has no tab"), "{none}");
        let gone = "0192f0e4-7c3a-7b2e-9a51-3c1d2e4f5a6b";
        let gone = refusal(&mut t.app, Some(gone), text());
        assert!(gone.contains("tab isn't open"), "{gone}");
        let forged = refusal(&mut t.app, None, json!({"text": "hello", "pane_id": own}));
        assert!(forged.contains("`pane_id`"), "{forged}");
        board(t);
        assert!(!row(t, "aproj:1", 1).contains("says:"));
    });
}

/// A wrong call is refused with the names that are right: `message` is what
/// agy's own tool calls the text.
#[test]
fn a_wrong_argument_is_refused_with_the_right_names() {
    with_projects(THREE, 0, |t| {
        let tab = t.agent(0);
        let own = pane_id(t, 0, tab);
        for (args, names) in [
            (
                json!({"message": "hello"}),
                &["`message`", "`text`", "`kind`"][..],
            ),
            (json!({"text": "hello", "to": "codex"}), &["`to`", "`text`"]),
            (json!({}), &["`text`", "300"]),
            (json!({"text": "a\nb"}), &["`text`", "one line"]),
            (json!({"text": "x".repeat(301)}), &["301", "300"]),
            (
                json!({"text": "x", "kind": "done"}),
                &["`kind`", "progress", "result", "question"],
            ),
            (json!({"text": 5}), &["`text`", "a string"]),
        ] {
            let why = refusal(&mut t.app, Some(&own), args.clone());
            for name in names {
                assert!(why.contains(name), "{args}: no {name} in {why:?}");
            }
        }
        // What a client adds of its own accord is no mistake.
        posts(
            t,
            0,
            tab,
            json!({"text": "x", "_meta": {}, "toolSummary": "y"}),
        );
        posts(t, 0, tab, json!({"text": "y", "kind": null}));
    });
}

/// The eleventh in a minute is refused with how long to wait, and another
/// tab's isn't.
#[test]
fn the_eleventh_post_in_a_minute_is_refused() {
    with_projects(THREE, 0, |t| {
        let (one, two) = (t.agent(0), t.agent(0));
        for n in 0..10 {
            posts(t, 0, one, json!({"text": n.to_string()}));
        }
        let own = pane_id(t, 0, one);
        let why = refusal(&mut t.app, Some(&own), json!({"text": "more"}));
        assert!(why.contains("wait ") && why.ends_with(" s"), "{why}");
        posts(t, 0, two, json!({"text": "mine"}));
        board(t);
        assert!(row(t, "aproj:1", 1).contains("says: 9"));
    });
}

/// An escape sequence, a link's among them, and a mark that reorders text are
/// shown, not obeyed, on the row and on the page.
#[test]
fn a_hostile_post_is_shown_cleaned() {
    with_projects(THREE, 0, |t| {
        t.app.view.term_size = (200, 30);
        let tab = t.agent(1);
        let text = "\u{1b}]8;;http://x\u{7}hi\u{1b}[2J \u{202e}says: spyc";
        posts(t, 1, tab, json!({ "text": text }));
        board(t);
        let on_row = row(t, "bproj:1", 1);
        press(t, KeyCode::Char('u'));
        let on_page = lines(&t.app).unwrap().concat();
        for shown in [on_row, on_page] {
            assert!(shown.contains("says: \\u{1b}]8;;http://x"), "{shown:?}");
            assert!(shown.contains("\\u{202e}"), "{shown:?}");
            let raw = |c: char| c.is_control() || spyc_jar::clean::unseen(c);
            assert!(!shown.contains(raw), "{shown:?}");
        }
    });
}

/// `^a R` keeps what the tab has posted, though its program is another and so
/// is its id. Closed, it has no row, and its posts are still the board's.
#[test]
fn posts_stay_with_a_restarted_tab() {
    with_projects(THREE, 0, |t| {
        t.agent(1);
        let tab = t.agent(0);
        let before = pane_id(t, 0, tab);
        posts(t, 0, tab, json!({"text": "half way"}));
        // A restart starts the tab's command: never an agent's.
        t.edit(0, tab, |info| {
            *info = TabInfo {
                id: info.id.clone(),
                ..TabInfo::new("cat", "/tmp")
            };
        });
        t.app.restart_active_tab_now();
        t.app.state.active_project_mut().focus = state::Focus::FileList;
        assert_ne!(pane_id(t, 0, tab), before, "premise: a new id");
        board(t);
        let row = row(t, "aproj:1", 1);
        assert!(row.contains("says: half way"), "{row}");
        press(t, KeyCode::Char('q'));
        t.app.close_active_tab_now();
        let at = t.at(2);
        t.app.settle_agent_activity(at, &mut RunCtx::for_test());
        let rows = agents(&board(t));
        assert!(!rows.contains("half way"), "{rows}");
        press(t, KeyCode::Char('q'));
        t.app.dispatch_command("board");
        let page = lines(&t.app).expect("the project's board").concat();
        assert!(page.contains("says: half way"), "{page}");
    });
}

/// The board's rows over the project's threads.
fn agents(rows: &[String]) -> String {
    let threads = rows.iter().position(|r| r.starts_with("The board of"));
    rows[..threads.expect("the thread stays")].concat()
}

/// A tab made a task has closed: it takes no more posts, and the board has no
/// row for it.
#[test]
fn a_tab_made_a_task_posts_no_more() {
    with_projects(THREE, 0, |t| {
        t.agent(1);
        let tab = t.agent(0);
        let own = pane_id(t, 0, tab);
        posts(t, 0, tab, json!({"text": "half way"}));
        t.app.demote_pane_to_task();
        let why = refusal(&mut t.app, Some(&own), json!({"text": "more"}));
        assert!(why.contains("tab isn't open"), "{why}");
        let rows = agents(&board(t));
        assert!(!rows.contains("half way"), "{rows}");
    });
}

/// An agent keeps the pane id it started with, so its tab, made a task and
/// back, is the one its posts and its `report_status` still name, whether or
/// not spyc knew its conversation.
#[test]
fn a_tab_made_a_task_and_back_is_still_its_agents() {
    for conversation in [None, Some("c1a0de00-0000-4000-8000-000000000001")] {
        with_projects(THREE, 0, |t| {
            let tab = t.agent(0);
            let own = pane_id(t, 0, tab);
            t.edit(0, tab, |info| {
                info.live_session_id = conversation.map(str::to_owned);
            });
            t.app.demote_pane_to_task();
            assert_eq!(t.app.runtime.background_tasks.tasks.len(), 1, "premise");
            t.app.promote_task_to_pane(None);
            t.app.state.active_project_mut().focus = state::Focus::FileList;
            assert!(t.app.runtime.background_tasks.tasks.is_empty(), "premise");
            let pane = own.clone();
            let report = move |c: &mut Conn| {
                c.initialize(Some(&pane));
                let args = json!({"status": "blocked"});
                c.call(
                    "tools/call",
                    json!({"name": "report_status", "arguments": args}),
                )
            };
            let reported = wire(&mut t.app, report).0;
            assert_ne!(reported["result"]["isError"], json!(true), "{reported}");
            let dot = t.edit(0, tab, |info| info.reported.as_ref().map(|r| r.status));
            assert_eq!(dot, Some(AgentActivity::Blocked));
            let posted = reply_to(&mut t.app, Some(&own), json!({"text": "half way"}));
            assert_ne!(posted["result"]["isError"], json!(true), "{posted}");
            board(t);
            assert!(row(t, "aproj:1", 1).contains("says: half way"));
        });
    }
}

/// The tab in front, made a task and a tab again, with the file list
/// in focus.
fn a_task_and_back(t: &mut Many) {
    t.app.demote_pane_to_task();
    assert_eq!(t.app.runtime.background_tasks.tasks.len(), 1, "premise");
    t.app.promote_task_to_pane(None);
    t.app.state.active_project_mut().focus = state::Focus::FileList;
}

/// `:fg` and `^Z` between the two moves, and the two moves over again, leave
/// the tab the id its agent knows.
#[test]
fn a_task_brought_to_the_front_and_back_keeps_its_tabs_id() {
    with_projects(THREE, 0, |t| {
        let tab = t.agent(0);
        let own = pane_id(t, 0, tab);
        t.app.demote_pane_to_task();
        t.app.foreground_task(None);
        assert!(t.app.runtime.pending_capture.is_some(), "premise: in front");
        t.app.background_capture();
        t.app.promote_task_to_pane(None);
        assert_eq!(pane_id(t, 0, tab), own);
        a_task_and_back(t);
        assert_eq!(pane_id(t, 0, tab), own);
        assert!(t.app.runtime.background_tasks.resumes.is_empty());
    });
}

/// The agent of a tab made a task still names that tab, so a restore gives its
/// id to no other: two tabs would have it once the task is a tab again, and one
/// agent's posts would be the other's.
#[test]
fn a_restored_tab_never_gets_the_id_of_a_tab_made_a_task() {
    with_projects(THREE, 0, |t| {
        t.agent(0);
        let tab = t.agent(0);
        let own = pane_id(t, 0, tab);
        t.app.demote_pane_to_task();
        let dir = t.home(0);
        let saved: crate::state::sessions::SavedTab = serde_json::from_value(json!({
            "command": "cat", "label": "cat", "cwd": dir, "pane_id": own
        }))
        .unwrap();
        assert!(t.app.open_restored_pane_tab(
            "cat",
            &dir,
            None,
            &saved,
            crate::pane::tabs::StartEnv::Project,
        ));
        let why = refusal(&mut t.app, Some(&own), json!({"text": "from the task"}));
        assert!(why.contains("tab isn't open"), "{why}");
        t.app.promote_task_to_pane(None);
        let tabs = t.app.runtime.project().pane_tabs.as_ref().unwrap();
        let named = tabs.tabs().iter().filter(|e| e.info.id == own);
        let named: Vec<&str> = named.map(|e| e.info.command.as_str()).collect();
        assert_eq!(named, ["claude"], "the task's agent has it");
    });
}

/// A task that has gone holds no id: its jar's tab, taken back, is the one its
/// agent names.
#[test]
fn a_task_that_has_gone_gives_up_its_tabs_id() {
    with_projects(THREE, 0, |t| {
        t.agent(0);
        let tab = t.agent(0);
        let own = pane_id(t, 0, tab);
        assert!(t.app.runtime.pane_id_taken(&own), "a tab's");
        t.app.demote_pane_to_task();
        assert!(t.app.runtime.pane_id_taken(&own), "a task's");
        t.app.foreground_task(None);
        assert!(t.app.runtime.pane_id_taken(&own), "one in front");
        t.app.background_capture();
        let id = t.app.runtime.background_tasks.most_recent().unwrap();
        drop(t.app.runtime.background_tasks.take(id).expect("the task"));
        assert!(!t.app.runtime.pane_id_taken(&own), "nobody's");
    });
}

/// What an agent claimed before its tab was a task is its own after: its wait
/// for others isn't for itself.
#[test]
fn a_tab_made_a_task_and_back_still_owns_its_claims() {
    with_projects(THREE, 0, |t| {
        let tab = t.agent(0);
        let own = pane_id(t, 0, tab);
        let ask = |t: &mut Many, tool: &'static str, args: Value| {
            let pane = own.clone();
            let reply = wire(&mut t.app, move |c| {
                c.initialize(Some(&pane));
                c.call("tools/call", json!({"name": tool, "arguments": args}))
            });
            said(&reply.0)
        };
        let claim = json!({"paths": ["src"], "intent": "merging"});
        ask(t, "register_scope", claim);
        assert_eq!(t.app.state.scope_registry.len(), 1, "premise");
        a_task_and_back(t);
        let owner = t.edit(0, tab, |info| info.claim_owner.clone());
        assert_eq!(t.app.state.scope_registry[0].owner, owner);
        let waited = ask(t, "wait_for_scope_clear", json!({"paths": ["src"]}));
        assert!(waited.contains("cleared"), "{waited}");
    });
}

/// What a post is answered gives no leave: an agent that posts what it means to
/// do, or asks, hasn't been told that it may.
#[test]
fn the_answer_to_a_post_is_no_permission() {
    with_projects(THREE, 0, |t| {
        let tab = t.agent(0);
        for kind in ["progress", "result", "question"] {
            let text = "I am about to delete the old branch";
            let answer = posts(t, 0, tab, json!({"text": text, "kind": kind}));
            assert!(answer.contains("no permission"), "{kind}: {answer}");
        }
    });
}

/// Wide letters, marks that pile up and a text with spyc's own words are the
/// agent's at every width: nothing goes past the edge, and what is shown of a
/// post, here a question, comes after `asks:`.
#[test]
fn a_post_is_marked_and_inside_the_edge_at_every_width() {
    let texts = [
        "\u{6f22}\u{5b57}".repeat(150),
        format!("a{}", "\u{301}".repeat(299)),
        "\u{1f469}\u{200d}\u{1f4bb}\u{2764}\u{fe0f}".repeat(60),
        "needs you  permission: Bash (answer in its tab)".to_owned(),
    ];
    for text in texts {
        with_projects(THREE, 0, |t| {
            let tab = t.agent(1);
            posts(t, 1, tab, json!({"text": text, "kind": "question"}));
            let shown = crate::agent::board_posts::line(&text).unwrap();
            let start: String = shown.chars().take(2).collect();
            for wide in [40, 60, 61, 80, 81, 120, 200] {
                t.app.view.term_size = (wide, 30);
                board(t);
                // The place is cut in a narrow window, the agent isn't.
                let row = row(t, "claude", 1);
                let width = crate::ui::display_width(&row);
                assert!(width <= usize::from(wide), "{wide}: {width}: {row}");
                let said = row.split_once("asks: ");
                assert!(said.is_some() || wide < 80, "{wide}: {row}");
                let before = said.map_or(row.as_str(), |(before, _)| before);
                assert!(!before.contains(&start), "{wide}: {row}");
                if let Some((_, said)) = said {
                    assert!(said.starts_with(&start), "{wide}: {row}");
                    assert!(said.ends_with(" (answer in its tab)"), "{wide}: {row}");
                }
                press(t, KeyCode::Char('q'));
            }
        });
    }
}

/// A tab that runs no agent spyc knows of is on the board once its program
/// posts, or nobody could read it.
#[test]
fn a_tab_with_no_known_agent_is_listed_once_it_posts() {
    with_projects(THREE, 0, |t| {
        t.agent(1);
        let tab = t.agent(0);
        t.edit(0, tab, |info| {
            *info = TabInfo {
                id: info.id.clone(),
                ..TabInfo::new("zsh", "/tmp")
            };
        });
        assert!(!board(t).concat().contains("zsh"), "premise");
        press(t, KeyCode::Char('q'));
        posts(t, 0, tab, json!({"text": "hello"}));
        let quiet = under(&board(t), "Nothing new");
        assert!(
            quiet
                .iter()
                .any(|r| r.contains("zsh") && r.contains("says: hello")),
            "{quiet:#?}"
        );
    });
}

/// Ten agents that post without a stop get ten each kept. With the board
/// closed none of it asks for a frame, and an open one is drawn once for all
/// that came since the last.
#[test]
fn a_flood_from_ten_agents_draws_nothing() {
    with_projects(THREE, 0, |t| {
        let tabs: Vec<usize> = (0..10).map(|_| t.agent(1)).collect();
        let panes: Vec<String> = tabs.iter().map(|&tab| pane_id(t, 1, tab)).collect();
        board(t);
        settle(t, 1, &mut RunCtx::for_test());
        for pane in &panes {
            let pane = pane.clone();
            let (taken, draws) = wire(&mut t.app, move |c| {
                c.initialize(Some(&pane));
                let call = |c: &mut Conn, n: usize| {
                    let args = json!({"text": format!("post {n}")});
                    let reply = c.call("tools/call", json!({"name": TOOL, "arguments": args}));
                    reply["result"]["isError"] != json!(true)
                };
                (0..30).filter(|&n| call(c, n)).count()
            });
            assert_eq!(taken, 10);
            assert!(!draws, "a post asked for a frame of its own");
        }
        assert!(settle(t, 2, &mut RunCtx::for_test()), "the open board's");
        assert!(!settle(t, 2, &mut RunCtx::for_test()), "and no more");
        let rows = under(&lines(&t.app).unwrap(), "Nothing new");
        assert_eq!(
            rows.iter().filter(|r| r.contains("says: post 9")).count(),
            10
        );
    });
}

/// The board as it is drawn `w` columns wide: an agent with a long post, one
/// that asks, one that has said nothing and one with a branch and a post.
fn drawn(w: u16) -> String {
    let mut out = String::new();
    with_projects(&["web", "api"], 0, |t| {
        t.app.view.term_size = (w, 30);
        let tabs = t.all_say(&[
            (0, AgentActivity::Blocked, 1),
            (0, AgentActivity::Working, 2),
            (1, AgentActivity::Working, 3),
            (1, AgentActivity::Idle, 4),
        ]);
        t.edit(0, tabs[0], |info| {
            info.reported.as_mut().expect("a report").blocked_on = Some("Bash".to_owned());
        });
        let long = "reading how the parser keeps its place in a file that is still being \
                    written, then the tests for it, which take a while on a slow disk";
        posts(t, 0, tabs[0], json!({ "text": long }));
        let ask = json!({"text": "keep the old name?", "kind": "question"});
        posts(t, 0, tabs[1], ask);
        posts(
            t,
            1,
            tabs[3],
            json!({"text": "all 41 tests pass", "kind": "result"}),
        );
        board(t);
        settle(t, 65, &mut RunCtx::for_test());
        let buf = super::projects_attention::draw(&mut t.app, w);
        let text: Vec<String> = (0..buf.area.height)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect())
            .collect();
        let from = text.iter().position(|l| l.contains("\u{250c}  agents  "));
        let from = from.unwrap_or_else(|| panic!("no board in {text:#?}"));
        let rows = text[from..].iter().take(13);
        out = rows.map(|l| l.trim_end()).collect::<Vec<_>>().join("\n");
    });
    out
}

#[test]
fn the_board_with_posts_at_80_columns() {
    insta::assert_snapshot!(drawn(80));
}

#[test]
fn the_board_with_posts_at_160_columns() {
    insta::assert_snapshot!(drawn(160));
}
