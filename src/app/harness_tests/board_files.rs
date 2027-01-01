//! The boards kept on disk (#817), from an agent's call over its own connection
//! to the file, to another spyc on the project and to a spyc started later.
//!
//! The thread that writes the files is the one in use. The faults of a disk are
//! tested in `crate::state::boards`.

use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};

use super::agent_board::{THREE, lines, press, settle};
use super::board_posts::{pane_id, refusal, reply_to, said};
use super::many_agents::{Many, with_projects};
use super::*;
use crate::mcp_cmd::{McpCommand, McpRequest, McpResponse};
use crate::pane::TabInfo;

/// The agent in `tab` of project `i` posts `text`. Returns the post's number,
/// as the agent is told it.
fn number(t: &mut Many, i: usize, tab: usize, text: &str) -> u64 {
    let pane = pane_id(t, i, tab);
    let reply = reply_to(&mut t.app, Some(&pane), json!({ "text": text }));
    let said = said(&reply);
    let number = said.strip_prefix("Posted as #");
    let number = number.and_then(|rest| rest.split_once('.')?.0.parse().ok());
    number.unwrap_or_else(|| panic!("no number in {said:?}"))
}

fn boards() -> PathBuf {
    crate::state::state_root()
        .expect("a pinned root")
        .join("boards")
}

/// The boards' files, by name.
pub(super) fn files() -> Vec<PathBuf> {
    let entries = std::fs::read_dir(boards()).into_iter().flatten();
    let mut files: Vec<PathBuf> = entries
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "jsonl"))
        .collect();
    files.sort();
    files
}

/// The lines of the one board there is.
fn file() -> Vec<Value> {
    let files = files();
    assert_eq!(files.len(), 1, "one board's file: {files:?}");
    let text = std::fs::read_to_string(&files[0]).unwrap();
    assert!(text.ends_with('\n'), "{text:?}");
    let lines = text.lines();
    lines
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// What `:board` shows, once the loop has settled until `there` is on it.
fn shown(t: &mut Many, there: &str) -> Vec<String> {
    let mut page = Vec::new();
    crate::patience::until(there, Duration::from_millis(5), || {
        settle(t, 1, &mut RunCtx::for_test());
        t.app.dispatch_command("board");
        let open = t.app.view.project().pager.is_some();
        page = lines(&t.app).unwrap_or_default();
        if open {
            press(t, KeyCode::Char('q'));
        }
        page.iter().any(|line| line.contains(there))
    });
    page
}

/// What an agent posted is on its row and its page after spyc has gone and
/// another took the tab up, its number is on it, and the next post counts on.
#[test]
fn a_post_is_there_for_the_next_spyc_on_the_session() {
    with_projects(THREE, 0, |t| {
        let tab = t.agent(1);
        let own = pane_id(t, 1, tab);
        assert_eq!(number(t, 1, tab, "the parser is done"), 1);
        let (mut next, _jars) = t.beside();
        next.agent(0);
        let tab = next.agent(1);
        next.edit(1, tab, |info| info.id.clone_from(&own));
        crate::patience::until("the post", Duration::from_millis(5), || {
            settle(&mut next, 1, &mut RunCtx::for_test());
            next.app.state.board_posts.newest(&own).is_some()
        });
        let row = super::agent_board::board(&mut next);
        let row = row.iter().find(|l| l.contains("bproj:1"));
        let row = row.expect("the agent's row");
        assert!(row.contains("says: the parser is done"), "{row}");
        assert_eq!(number(&mut next, 1, tab, "and its tests"), 2);
    });
}

/// The file and its folder are the user's alone. The first line has the version
/// and the project, and each post is one line with who wrote it.
#[test]
fn a_boards_file_is_private_and_says_whose_it_is() {
    with_projects(THREE, 0, |t| {
        t.agent(1);
        let tab = t.agent(1);
        number(t, 1, tab, "a \u{1b}[2J \"quote\"");
        let mode = |path: &PathBuf| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&boards()), mode(&files()[0])), (0o700, 0o600));
        let name = files()[0].file_name().unwrap().to_owned();
        assert!(name.to_string_lossy().starts_with("bproj."), "{name:?}");
        let lines = file();
        let home = t.home(1);
        assert_eq!(lines.len(), 2, "{lines:#?}");
        assert_eq!(lines[0]["board"], json!(1));
        assert_eq!(lines[0]["project"], json!(home.to_str().unwrap()));
        let own = pane_id(t, 1, tab);
        let at = lines[1]["at"].as_i64().expect("a time");
        assert_eq!(
            lines[1],
            json!({
                "post": 1, "at": at, "kind": "progress", "title": "a \\u{1b}[2J \"quote\"",
                "tab": own, "agent": "claude", "place": "bproj:2"
            })
        );
    });
}

/// Two spycs on one project count on from each other's posts, and `:board`
/// shows what both wrote, the latest first, and who.
#[test]
fn two_spycs_share_a_projects_board() {
    with_projects(THREE, 0, |t| {
        let (mut other, _jars) = t.beside();
        t.agent(0);
        other.agent(0);
        let numbers = [
            number(t, 0, 0, "one here"),
            number(&mut other, 0, 0, "one there"),
            number(&mut other, 0, 0, "two there"),
            number(t, 0, 0, "two here"),
        ];
        assert_eq!(numbers, [1, 2, 3, 4]);
        for spyc in [t, &mut other] {
            let page = shown(spyc, "two here");
            let page = shown(
                spyc,
                if page.len() == 4 {
                    "two here"
                } else {
                    "two there"
                },
            );
            assert_eq!(page.len(), 4, "{page:#?}");
            for (line, (number, text)) in page.iter().zip([
                ("#4 ", "says: two here"),
                ("#3 ", "says: two there"),
                ("#2 ", "says: one there"),
                ("#1 ", "says: one here"),
            ]) {
                assert!(line.starts_with(number) && line.ends_with(text), "{line}");
                assert!(line.contains("claude aproj:1"), "{line}");
            }
        }
    });
}

/// `:board` asks the disk, and its page has what it says, with no watcher to tell of
/// it: over an old page, and where nothing was known. A page the user has left stays
/// away.
#[test]
fn board_shows_what_another_spyc_posted_since() {
    with_projects(THREE, 0, |t| {
        let (mut other, _jars) = t.beside();
        t.agent(0);
        other.agent(0);
        let asks = |t: &mut Many| {
            t.app.dispatch_command("board");
            t.app.flush_boards();
            lines(&t.app).unwrap_or_default()
        };
        settle(t, 1, &mut RunCtx::for_test());
        t.app.flush_boards();
        number(&mut other, 0, 0, "one there");
        let page = asks(t);
        assert_eq!(page.len(), 1, "nothing was known: {page:?}");
        number(&mut other, 0, 0, "two there");
        let page = asks(t);
        assert_eq!(page.len(), 2, "an old page: {page:?}");
        number(&mut other, 0, 0, "three there");
        t.app.dispatch_command("board");
        press(t, KeyCode::Char('q'));
        t.app.flush_boards();
        assert_eq!(lines(&t.app), None, "the user left it");
        assert_eq!(asks(t).len(), 3);
    });
}

/// Another project's board is another's, though both folders have one name.
#[test]
fn projects_of_one_name_have_a_board_each() {
    with_projects(&["a/web", "b/web"], 0, |t| {
        t.agent(0);
        t.agent(1);
        assert_eq!(number(t, 0, 0, "in a"), 1);
        assert_eq!(number(t, 1, 0, "in b"), 1);
        let names = files();
        assert_eq!(names.len(), 2, "{names:?}");
        assert_eq!(shown(t, "in a").len(), 1);
    });
}

/// A project with no home has its board in memory: the agent is told, and no
/// file is made.
#[test]
fn a_project_with_no_home_keeps_its_board_in_memory() {
    with_projects(THREE, 0, |t| {
        t.agent(0);
        t.app.state.active_project_mut().home = None;
        let own = pane_id(t, 0, 0);
        let reply = reply_to(&mut t.app, Some(&own), json!({"text": "hello"}));
        let told = said(&reply);
        assert!(told.starts_with("Posted as #1."), "{told}");
        assert!(told.contains("memory only"), "{told}");
        assert_eq!(number(t, 0, 0, "again"), 2);
        assert_eq!(shown(t, "hello").len(), 2);
        assert_eq!(files(), Vec::<PathBuf>::new());
    });
}

/// A project folder moved while spyc has it open keeps its board there, and a
/// spyc that opens it at its new place starts with an empty one.
#[test]
fn a_moved_project_folder_starts_a_board_where_it_is_opened_next() {
    with_projects(THREE, 0, |t| {
        t.agent(0);
        assert_eq!(number(t, 0, 0, "before"), 1);
        let (was, now) = (t.home(0), t.home(0).with_file_name("moved"));
        std::fs::rename(&was, &now).unwrap();
        let own = pane_id(t, 0, 0);
        let posted = |t: &mut Many, text| {
            let (reply, answer) = std::sync::mpsc::channel();
            t.app.route_mcp_request(asks(&own, text, reply));
            match answer.recv().expect("an answer") {
                McpResponse::Ok { message } => message,
                McpResponse::Error { message } => panic!("refused: {message}"),
            }
        };
        let after = posted(t, "after");
        assert!(after.starts_with("Posted as #2."), "{after}");
        t.app.state.active_project_mut().home = Some(now);
        let there = posted(t, "at its new place");
        assert!(there.starts_with("Posted as #1."), "{there}");
        assert_eq!(files().len(), 2);
    });
}

/// `:board clear` asks, and at `y` alone takes every post out of the file, for
/// the other spyc too. The numbers go on.
#[test]
fn board_clear_takes_the_words_out_of_the_file() {
    with_projects(THREE, 0, |t| {
        t.agent(0);
        number(t, 0, 0, "a secret");
        number(t, 0, 0, "another");
        t.app.dispatch_command("board clear");
        let asked = match &t.app.state.mode {
            Mode::Prompting(prompt) => prompt.prefix.clone(),
            Mode::Normal => panic!("it asked nothing"),
        };
        assert!(
            asked.contains("2 posts") && asked.contains("aproj"),
            "{asked}"
        );
        press(t, KeyCode::Char('n'));
        assert_eq!(shown(t, "a secret").len(), 2, "kept");
        t.app.dispatch_command("board clear");
        press(t, KeyCode::Char('y'));
        crate::patience::until("the clear", Duration::from_millis(5), || {
            settle(t, 1, &mut RunCtx::for_test());
            t.app
                .flash_text()
                .is_some_and(|f| f.contains("cleared of 2 posts"))
        });
        let text = std::fs::read_to_string(&files()[0]).unwrap();
        assert!(
            !text.contains("secret") && !text.contains("another"),
            "{text}"
        );
        let own = pane_id(t, 0, 0);
        assert_eq!(t.app.state.board_posts.newest(&own), None, "on its row");
        assert_eq!(number(t, 0, 0, "later"), 3);
        assert_eq!(shown(t, "later").len(), 1);
    });
}

/// A board that is there and can't be read isn't said to be empty: `:board`
/// says why, and goes on once it can be read.
#[test]
fn board_says_why_a_file_cant_be_read() {
    with_projects(THREE, 0, |t| {
        t.agent(0);
        number(t, 0, 0, "before");
        let path = files()[0].clone();
        let was = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, "{\"board\":2}\n").unwrap();
        let (mut next, _jars) = t.beside();
        next.agent(0);
        crate::patience::until("why", Duration::from_millis(5), || {
            settle(&mut next, 1, &mut RunCtx::for_test());
            next.app.dispatch_command("board");
            let said = next.app.flash_text().unwrap_or_default();
            said.contains("newer spyc")
        });
        std::fs::write(&path, was).unwrap();
        assert_eq!(shown(&mut next, "before").len(), 1);
    });
}

/// A project's folder may have any name: what `:board` shows of it is cleaned
/// for the spyc that wrote the post, as for the one that reads it.
#[test]
fn a_writers_place_is_cleaned() {
    with_projects(&["a\u{202e}b"], 0, |t| {
        t.agent(0);
        number(t, 0, 0, "hello");
        let page = shown(t, "hello").concat();
        assert!(!page.contains('\u{202e}'), "{page:?}");
        assert!(page.contains("\\u{202e}b:1"), "{page:?}");
    });
}

#[test]
fn board_takes_no_other_word() {
    with_projects(THREE, 0, |t| {
        t.app.dispatch_command("board wipe");
        let said = t.app.flash_text().unwrap_or_default();
        assert!(
            said.contains(":board [clear]") && said.contains("wipe"),
            "{said}"
        );
    });
}

/// The event log says that a post came, its number and its length, and not a
/// word of it.
#[test]
fn the_event_log_has_no_word_of_a_post() {
    with_projects(THREE, 0, |t| {
        t.agent(1);
        number(t, 1, 0, "the password is hunter2");
        t.app.settle_events();
        let events = t.app.state.events.iter();
        let events: Vec<_> = events.map(state::events::Event::to_line).collect();
        let own: Vec<_> = events
            .iter()
            .filter(|e| e.contains("#1 progress"))
            .collect();
        assert_eq!(own.len(), 1, "{events:#?}");
        assert!(
            own[0].contains("23 characters") && own[0].contains("bproj"),
            "{own:?}"
        );
        let all = events.concat();
        assert!(
            !all.contains("hunter2") && !all.contains("password"),
            "{events:#?}"
        );
    });
}

/// On a disk that can't be written the agent hears that nothing was posted and
/// why, and nobody is shown the post. Once it can, it posts again.
#[test]
fn a_post_that_cant_be_written_is_refused_with_why() {
    with_projects(THREE, 0, |t| {
        t.agent(0);
        assert_eq!(number(t, 0, 0, "before"), 1);
        let allow = |mode| {
            let to = |path, mode| {
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
            };
            to(files()[0].clone(), mode);
        };
        allow(0o400);
        let own = pane_id(t, 0, 0);
        let why = refusal(&mut t.app, Some(&own), json!({"text": "lost"}));
        assert!(why.contains("nothing was posted"), "{why}");
        assert!(why.contains("can't be written"), "{why}");
        allow(0o600);
        assert_eq!(shown(t, "before").len(), 1, "a refused one is shown");
        assert_eq!(number(t, 0, 0, "after"), 2);
    });
}

/// With no thread to be had the post is refused, and the next one is taken.
#[test]
fn a_post_with_no_thread_to_write_it_is_refused() {
    with_projects(THREE, 0, |t| {
        t.agent(0);
        let own = pane_id(t, 0, 0);
        let post = |t: &mut Many| {
            let (reply, answer) = std::sync::mpsc::channel();
            t.app.route_mcp_request(asks(&own, "hello", reply));
            answer
        };
        // A spyc whose thread hasn't started: the tab's own start is over.
        let (mut fresh, _jars) = t.beside();
        let tab = fresh.agent(0);
        fresh.edit(0, tab, |info| info.id.clone_from(&own));
        let answer = crate::threads::with_no_threads(|| post(&mut fresh));
        match answer.recv().expect("an answer") {
            McpResponse::Error { message } => {
                assert!(message.contains("nothing was posted"), "{message}");
                assert!(message.contains("no thread"), "{message}");
            }
            McpResponse::Ok { message } => panic!("posted: {message}"),
        }
        assert!(matches!(
            post(&mut fresh).recv(),
            Ok(McpResponse::Ok { .. })
        ));
    });
}

/// A post of the agent in `pane`, as its connection's thread asks it.
fn asks(pane: &str, text: &str, reply: std::sync::mpsc::Sender<McpResponse>) -> McpRequest {
    McpRequest {
        command: McpCommand::PostToBoard {
            pane_id: pane.to_owned(),
            kind: crate::agent::board_posts::Kind::Progress,
            text: text.to_owned(),
            body: String::new(),
            answers: None,
        },
        reply,
        project: None,
        pane_id: Some(pane.to_owned()),
        conn: None,
    }
}

/// While another spyc has the boards locked the loop goes on: the agent has no
/// answer yet, and what it posted is on no row. The answer comes once the post
/// is written.
#[test]
fn the_loop_never_waits_for_the_disk() {
    use rustix::fs::{FlockOperation, flock};
    with_projects(THREE, 0, |t| {
        t.agent(0);
        assert_eq!(number(t, 0, 0, "before"), 1);
        let own = pane_id(t, 0, 0);
        let lock = std::fs::File::open(boards().join("changing.lock")).unwrap();
        flock(&lock, FlockOperation::LockExclusive).unwrap();
        let (reply, answer) = std::sync::mpsc::channel();
        t.app.route_mcp_request(asks(&own, "held up", reply));
        settle(t, 1, &mut RunCtx::for_test());
        let newest = t.app.state.board_posts.newest(&own);
        assert_eq!(newest.map(|post| post.text.as_str()), Some("before"));
        assert!(answer.try_recv().is_err(), "answered before it was written");
        assert_eq!(file().len(), 2, "written under another's lock");
        flock(&lock, FlockOperation::Unlock).unwrap();
        let answered = answer.recv().expect("an answer");
        assert!(matches!(&answered, McpResponse::Ok { message } if message.contains("#2")));
        assert_eq!(file().len(), 3);
        assert_eq!(shown(t, "held up").len(), 2);
    });
}

/// A tab is restarted, twice, while its first post waits for the disk: the file says
/// that the tab goes on, so the post is its own for the next spyc too. One that never
/// posted is no line of it.
#[test]
fn a_post_that_waits_as_its_tab_is_restarted_stays_its_own() {
    use rustix::fs::{FlockOperation, flock};
    with_projects(THREE, 0, |t| {
        let (quiet, tab) = (t.agent(0), t.agent(0));
        assert_eq!(number(t, 0, quiet, "of another tab"), 1);
        let restart = |t: &mut Many| {
            t.edit(0, tab, |info| {
                *info = TabInfo {
                    id: info.id.clone(),
                    ..TabInfo::new("cat", "/tmp")
                };
            });
            t.app.restart_active_tab_now();
            pane_id(t, 0, tab)
        };
        let silent = restart(t);
        t.app.land_starting_tabs();
        // The next start is held before it ends the program there: once that has
        // ended, a restart is left to the start in flight, and the id stays.
        let tabs = t.app.runtime.project().pane_tabs.as_ref();
        let jar = tabs.and_then(|tabs| tabs.tabs()[tab].pane.jar_socket());
        let jar = jar.expect("the tab's jar").display().to_string();
        let (go, held) = std::sync::mpsc::channel::<()>();
        let holds = Box::new(move || _ = held.recv());
        (crate::app::pane_starts::BEFORE_LAUNCH.lock().unwrap()).push((jar, holds));
        let lock = std::fs::File::open(boards().join("changing.lock")).unwrap();
        flock(&lock, FlockOperation::LockExclusive).unwrap();
        let (reply, answer) = std::sync::mpsc::channel();
        t.app.route_mcp_request(asks(&silent, "held up", reply));
        let second = restart(t);
        let third = restart(t);
        drop(go);
        flock(&lock, FlockOperation::Unlock).unwrap();
        assert!(matches!(answer.recv(), Ok(McpResponse::Ok { .. })));
        t.app.flush_boards();
        let lines = file();
        let renamed: Vec<_> = lines
            .iter()
            .filter(|line| line["was"].is_string())
            .collect();
        let ids = |line: &&Value| (line["was"].clone(), line["tab"].clone());
        assert_eq!(
            renamed.iter().map(ids).collect::<Vec<_>>(),
            [
                (json!(silent), json!(second)),
                (json!(second), json!(third))
            ]
        );
    });
}

/// spyc on its way out, by `:q`, `^d` or `:upgrade`, first has what it took
/// written and answered.
#[test]
fn what_was_taken_is_written_before_spyc_goes() {
    with_projects(THREE, 0, |t| {
        t.agent(0);
        let own = pane_id(t, 0, 0);
        let answers: Vec<_> = (0..5)
            .map(|n| {
                let (reply, answer) = std::sync::mpsc::channel();
                t.app
                    .route_mcp_request(asks(&own, &format!("post {n}"), reply));
                answer
            })
            .collect();
        t.app.flush_boards();
        for answer in answers {
            assert!(matches!(answer.try_recv(), Ok(McpResponse::Ok { .. })));
        }
        assert_eq!(file().len(), 6);
    });
}

/// The other spyc's posts come by the watcher: its folder is watched, and a
/// change to a board has the loop look. A change elsewhere hasn't, nor has
/// the lock that each look takes.
#[test]
fn a_change_in_the_boards_folder_is_looked_at() {
    with_projects(THREE, 0, |t| {
        let (mut other, _jars) = t.beside();
        t.agent(0);
        other.agent(0);
        settle(t, 0, &mut RunCtx::for_test());
        crate::patience::until("the folder", Duration::from_millis(5), || {
            settle(t, 0, &mut RunCtx::for_test());
            t.app.runtime.pickers.boards.files.folder().is_some()
        });
        let folder = t
            .app
            .runtime
            .pickers
            .boards
            .files
            .folder()
            .unwrap()
            .to_path_buf();
        assert!(t.app.config_parents().contains(&folder), "it isn't watched");
        // The board is opened on its own thread, which could come after the post.
        t.app.flush_boards();
        number(&mut other, 0, 0, "from the other");
        let theirs = pane_id(&mut other, 0, 0);
        let change = |path: PathBuf| {
            notify::Event::new(notify::EventKind::Modify(notify::event::ModifyKind::Any))
                .add_path(path)
        };
        let mut ctx = RunCtx::for_test();
        let heard = |t: &mut Many, ctx: &mut RunCtx, event| {
            ctx.fs_pending.push(event);
            let now = t.at(1);
            t.app.ingest_fs_and_maybe_refresh(now, ctx);
            t.app.flush_boards();
            t.app.state.board_posts.newest(&theirs).is_some()
        };
        assert!(
            !heard(t, &mut ctx, change(t.home(0).join("x"))),
            "elsewhere"
        );
        let lock = change(folder.join("changing.lock"));
        assert!(!heard(t, &mut ctx, lock), "a look asks for the next");
        let file = folder.join(files()[0].file_name().unwrap());
        assert!(heard(t, &mut ctx, change(file)));
    });
}
