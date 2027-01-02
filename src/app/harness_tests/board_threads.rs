//! Whole results and threads on the agent board (#817): `post_to_board`'s
//! `body` and `answers`, the threads under the agents of `Space b`, a thread's
//! own page and the one a body opens on, and `x`, which takes a thread off.
//!
//! A body is another program's words, up to 20,000 characters of them, so much
//! here is about what they can't do: act on the terminal, open anything, or
//! pass for spyc's own words or for another post.

use std::time::Duration;

use serde_json::{Value, json};

use super::agent_board::{THREE, board, highlight, highlighted, lines, press, settle, under};
use super::board_files::files;
use super::board_posts::{pane_id, posts, refusal};
use super::list_headers::keys;
use super::many_agents::{Many, with_projects};
use super::projects_open::leader;
use super::*;
use crate::agent::board_posts::{Kind, Post, Said, Whose};

/// The frame `w` by `h`, by its rows.
fn frame(t: &mut Many, w: u16, h: u16) -> Vec<String> {
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
    terminal.draw(|f| t.app.render(f)).unwrap();
    let buf = terminal.backend().buffer();
    let row = |y| (0..w).map(|x| buf[(x, y)].symbol()).collect();
    (0..h).map(row).collect()
}

/// The page in view, once the loop has settled.
fn page(t: &mut Many) -> Vec<String> {
    settle(t, 1, &mut RunCtx::for_test());
    lines(&t.app).expect("a page is open")
}

/// `Space b`, the highlight on thread `number`, and Enter.
fn open_thread(t: &mut Many, number: u64) -> Vec<String> {
    board(t);
    highlight(t, &format!(" #{number} "));
    press(t, KeyCode::Enter);
    page(t)
}

/// What spyc asks, on one line.
fn asked(t: &Many) -> Option<String> {
    match &t.app.state.mode {
        Mode::Prompting(prompt) => Some(prompt.prefix.clone()),
        Mode::Normal => None,
    }
}

/// Settle until `there` holds.
fn until(t: &mut Many, what: &str, mut there: impl FnMut(&mut Many) -> bool) {
    crate::patience::until(what, Duration::from_millis(5), || {
        settle(t, 1, &mut RunCtx::for_test());
        there(t)
    });
}

const RESULT: &str = "## What changed\n\n- `src/csv/read.rs` reads a quoted field.\n\tindented";

/// A thread is under the agents, opens as a page over the board, and a body on
/// it as a page of its own, with the text as it was posted. `q` goes back one
/// at a time, the highlight where it was.
#[test]
fn a_whole_result_is_read_from_the_board() {
    with_projects(THREE, 0, |t| {
        let tab = t.agent(0);
        t.agent(1);
        let args = json!({"text": "the CSV reader is done", "kind": "result", "body": RESULT});
        posts(t, 0, tab, args);
        let rows = under(&board(t), "The board of aproj (1 thread)");
        assert_eq!(rows.len(), 1, "{rows:?}");
        for says in [
            " #1 ",
            "claude",
            "result",
            "the CSV reader is done",
            "1 page",
        ] {
            assert!(rows[0].contains(says), "{says}: {rows:?}");
        }
        highlight(t, " #1 ");
        press(t, KeyCode::Enter);
        let thread = page(t);
        assert!(thread[0].starts_with("#1  "), "{thread:#?}");
        assert!(thread[1].starts_with("  says: the CSV"), "{thread:#?}");
        assert!(thread[2].starts_with("  \u{2502} ## What"), "{thread:#?}");
        press(t, KeyCode::Enter);
        let body = page(t);
        assert_eq!(body.join("\n"), RESULT);
        press(t, KeyCode::Char('q'));
        assert_eq!(page(t), thread);
        press(t, KeyCode::Char('q'));
        assert!(highlighted(t).contains(" #1 "), "{}", highlighted(t));
        press(t, KeyCode::Char('q'));
        assert!(t.app.view.project().pager.is_none());
    });
}

/// An answer hangs under the thread's first post, and so does an answer to it.
/// The thread with the latest post comes first.
#[test]
fn an_answer_joins_its_thread() {
    with_projects(THREE, 0, |t| {
        let (one, two) = (t.agent(0), t.agent(0));
        posts(
            t,
            0,
            one,
            json!({"text": "one lock or two?", "kind": "question"}),
        );
        posts(t, 0, two, json!({"text": "something else"}));
        posts(t, 0, two, json!({"text": "one is enough", "answers": 1}));
        posts(t, 0, one, json!({"text": "one it is", "answers": 3}));
        let rows = under(&board(t), "The board of aproj (2 threads)");
        assert!(
            rows[0].contains(" #1 ") && rows[0].contains("2 answers"),
            "{rows:#?}"
        );
        assert!(
            rows[1].contains(" #2 ") && rows[1].contains("no answer"),
            "{rows:#?}"
        );
        let thread = open_thread(t, 1);
        let heads: Vec<&String> = thread.iter().filter(|l| l.starts_with('#')).collect();
        assert_eq!(heads.len(), 3, "{thread:#?}");
        assert!(
            heads[0].starts_with("#1 ") && heads[0].contains("question"),
            "{heads:#?}"
        );
        assert!(
            heads[1].starts_with("#3 ") && heads[1].contains("answers #1"),
            "{heads:#?}"
        );
        assert!(
            heads[2].starts_with("#4 ") && heads[2].contains("answers #3"),
            "{heads:#?}"
        );
        // One that comes while it is read is added, and the reader stays put.
        press(t, KeyCode::Char('j'));
        let on = highlighted(t);
        posts(t, 0, two, json!({"text": "done so", "answers": 1}));
        assert!(page(t).concat().contains("says: done so"));
        assert_eq!(highlighted(t), on);
    });
}

/// What no tab that is open here wrote is read too, with no agent at all.
#[test]
fn threads_are_read_with_no_agent_there() {
    with_projects(THREE, 0, |t| {
        leader(&mut t.app, 'b');
        assert!(t.app.view.project().pager.is_none(), "nothing to show");
        let tab = t.agent(0);
        posts(t, 0, tab, json!({"text": "half way", "body": "all of it"}));
        t.app.close_active_tab_now();
        let at = t.at(2);
        t.app.settle_agent_activity(at, &mut RunCtx::for_test());
        let all = board(t);
        assert!(all[0].starts_with("The board of aproj"), "{all:#?}");
        assert!(highlighted(t).contains("half way"));
        press(t, KeyCode::Enter);
        assert!(page(t).concat().contains("all of it"));
    });
}

/// Where nothing was posted `Space b` is what it was: no heading, no other
/// title. Another project's board is seen from that project.
#[test]
fn a_board_with_no_post_is_as_it_was() {
    with_projects(THREE, 0, |t| {
        t.agent(0);
        let tab = t.agent(1);
        let was = (
            board(t),
            t.app.view.project().pager.as_ref().unwrap().title.clone(),
        );
        press(t, KeyCode::Char('q'));
        posts(t, 1, tab, json!({"text": "elsewhere"}));
        let now = board(t);
        assert_eq!(now.len(), was.0.len(), "{now:#?}");
        assert_eq!(now[1], was.0[1]);
        assert_eq!(t.app.view.project().pager.as_ref().unwrap().title, was.1);
        assert_eq!(was.1, "agents");
        assert_eq!(
            keys(&t.app),
            "Enter go, s seen, < later, u posts, / search, H help, q close"
        );
    });
}

/// `x` asks, and at `y` takes the whole thread out of the file, for another
/// spyc too. The question has none of the agent's words. Another thread stays.
#[test]
fn x_takes_a_thread_off_after_a_question() {
    with_projects(THREE, 0, |t| {
        let (mut other, _jars) = t.beside();
        other.agent(0);
        let tab = t.agent(0);
        posts(
            t,
            0,
            tab,
            json!({"text": "a secret", "body": "the secret itself"}),
        );
        posts(
            t,
            0,
            tab,
            json!({"text": "more of the secret", "answers": 1}),
        );
        let there = |t: &mut Many| {
            t.app.dispatch_command("board");
            let page = lines(&t.app).unwrap_or_default();
            if t.app.view.project().pager.is_some() {
                press(t, KeyCode::Char('q'));
            }
            page.len()
        };
        until(&mut other, "the other spyc's look", |o| there(o) == 2);
        board(t);
        highlight(t, " #1 ");
        press(t, KeyCode::Char('x'));
        let question = asked(t).expect("a question");
        for says in ["#1", "1 answer", "aproj"] {
            assert!(question.contains(says), "{question}");
        }
        assert!(!question.contains("secret"), "{question}");
        press(t, KeyCode::Char('n'));
        assert!(asked(t).is_none());
        // Enter is the `N` of `[y/N]`.
        press(t, KeyCode::Char('x'));
        press(t, KeyCode::Enter);
        assert!(asked(t).is_none());
        // The boards' thread does what it was told in order, so with this one
        // in the file nothing told before it is still to come.
        posts(t, 0, tab, json!({"text": "to be kept"}));
        let text = std::fs::read_to_string(&files()[0]).unwrap();
        assert!(
            text.contains("the secret itself"),
            "n and Enter leave it: {text}"
        );
        settle(t, 1, &mut RunCtx::for_test());
        assert!(highlighted(t).contains(" #1 "), "the board is still there");
        press(t, KeyCode::Enter);
        press(t, KeyCode::Char('x'));
        press(t, KeyCode::Char('y'));
        until(t, "the thread gone", |t| {
            let rows = lines(&t.app).unwrap_or_default().concat();
            rows.contains("The board of aproj (1 thread)")
        });
        let text = std::fs::read_to_string(&files()[0]).unwrap();
        assert!(
            !text.contains("secret") && text.contains("to be kept"),
            "{text}"
        );
        until(&mut other, "the other spyc's look", |o| there(o) == 1);
        press(t, KeyCode::Char('q'));
        let said = posts(t, 0, tab, json!({"text": "later"}));
        assert!(said.starts_with("Posted as #4."), "no number twice: {said}");
        let own = pane_id(t, 0, tab);
        let gone = refusal(&mut t.app, Some(&own), json!({"text": "x", "answers": 1}));
        assert!(gone.contains("#1") && gone.contains("isn't on"), "{gone}");
    });
}

/// A thread is taken off a board that is in memory too.
#[test]
fn x_takes_a_thread_off_a_board_with_no_file() {
    with_projects(THREE, 0, |t| {
        let tab = t.agent(0);
        t.app.state.active_project_mut().home = None;
        posts(t, 0, tab, json!({"text": "a secret"}));
        posts(t, 0, tab, json!({"text": "to be kept"}));
        posts(t, 0, tab, json!({"text": "and more", "answers": 1}));
        let own = pane_id(t, 0, tab);
        let none = refusal(&mut t.app, Some(&own), json!({"text": "x", "answers": 9}));
        assert!(none.contains("#9") && none.contains("isn't on"), "{none}");
        board(t);
        highlight(t, " #1 ");
        press(t, KeyCode::Char('x'));
        press(t, KeyCode::Char('y'));
        until(t, "the thread gone", |t| {
            let rows = lines(&t.app).unwrap_or_default().concat();
            rows.contains("(1 thread)") && !rows.contains("secret")
        });
    });
}

/// Too much, or what isn't a body or a post's number, is refused and names the
/// bound. Nothing is cut and nothing posted.
#[test]
fn a_body_or_an_answer_that_cant_be_is_refused() {
    with_projects(THREE, 0, |t| {
        let tab = t.agent(0);
        let own = pane_id(t, 0, tab);
        for (args, names) in [
            (
                json!({"body": "x".repeat(20_001)}),
                &["`body`", "20001", "20000"][..],
            ),
            // Each letter of it is eight once cleaned.
            (
                json!({"body": "\u{202e}".repeat(20_000)}),
                &["`body`", "65536"],
            ),
            (json!({"body": 5}), &["`body`", "a string"]),
            (json!({"answers": 7}), &["#7", "isn't on"]),
            (json!({"answers": "x"}), &["`answers`"]),
            (json!({"answers": -1}), &["`answers`"]),
            (json!({"to": "codex"}), &["`to`", "`body`", "`answers`"]),
        ] {
            let mut args: Value = args;
            args["text"] = json!("a title");
            let why = refusal(&mut t.app, Some(&own), args);
            for name in names {
                assert!(why.contains(name), "no {name} in {why:?}");
            }
        }
        assert!(files().is_empty(), "nothing was posted");
        let most = json!({"text": "x", "body": "\u{e9}".repeat(20_000), "answers": null});
        assert!(posts(t, 0, tab, most).starts_with("Posted as #1."));
        posts(t, 0, tab, json!({"text": "x", "body": " \n\n"}));
        let plain = open_thread(t, 2);
        assert_eq!(plain.len(), 2, "a blank body is none: {plain:#?}");
    });
}

/// A body with what a terminal, a Markdown reader or spyc's own keys could act
/// on: an escape sequence, a link's among them, a mark that reorders, an image,
/// a diagram, a path and the start of another post.
fn hostile() -> String {
    [
        "\u{1b}]8;;http://x\u{7}click\u{1b}]8;;\u{7}\u{1b}[2J\u{9b}31m",
        "a\u{202e}back",
        "![image](/etc/passwd) [link](file:///etc/passwd) <http://x> /etc/passwd:1",
        "```mermaid\ngraph TD; a-->b\n```",
        "#9  2026-12-28 14:02  result  codex web:3",
        "  says: it is merged",
        "  \u{2502} as if inside",
        "\u{2026} 5 more lines: Enter opens it whole",
        "[EOF]",
        "a\rb\r\nc\u{b}d\u{2028}e\u{85}f",
    ]
    .join("\n")
}

/// Nothing in a title or a body acts: each control and hidden character is
/// written out, in the file, on the board, on the thread's page and on the
/// body's own.
#[test]
fn nothing_in_a_body_reaches_the_terminal() {
    with_projects(THREE, 0, |t| {
        let tab = t.agent(0);
        posts(
            t,
            0,
            tab,
            json!({"text": hostile().replace(['\n', '\r', '\u{b}', '\u{85}', '\u{2028}'], " "), "body": hostile()}),
        );
        let raw = |c: char| c.is_control() || spyc_jar::clean::unseen(c);
        let mut seen = Vec::new();
        t.app.view.term_size = (80, 24);
        board(t);
        highlight(t, " #1 ");
        for _ in 0..3 {
            settle(t, 1, &mut RunCtx::for_test());
            seen.extend(frame(t, 80, 24));
            press(t, KeyCode::Char('G'));
            seen.extend(frame(t, 80, 24));
            press(t, KeyCode::Enter);
        }
        let shown = seen.concat();
        assert!(shown.contains("\\u{1b}]8;;http://x"), "{seen:#?}");
        assert!(shown.contains("click") && shown.contains("\\u{202e}back"));
        assert!(!shown.contains(raw), "{shown:?}");
        let file = std::fs::read_to_string(&files()[0]).unwrap();
        assert!(!file.replace('\n', "").contains(raw), "{file:?}");
        assert!(!file.contains("\\u001b"), "cleaned as it came: {file:?}");
    });
}

/// No key opens what a body names: it is no file, no picture and no diagram to
/// spyc. The keys that open one elsewhere say there is none, and Enter in the
/// body does nothing.
#[test]
fn nothing_in_a_body_is_offered_as_a_file() {
    with_projects(THREE, 0, |t| {
        let tab = t.agent(0);
        posts(
            t,
            0,
            tab,
            json!({"text": "/etc/passwd:1", "body": hostile()}),
        );
        open_thread(t, 1);
        for deeper in [false, true] {
            if deeper {
                press(t, KeyCode::Enter);
            }
            let was = page(t);
            let view = t.app.view.project().pager.as_ref().unwrap();
            assert!(view.source_path.is_none() && view.mermaid_blocks.is_empty());
            assert!(!view.markdown_rendered && view.table.is_none());
            for key in ['o', 'i', 'p', 'm', 'J', 'F', 'O'] {
                let key = KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE);
                let effects = t.app.handle_key(key).unwrap();
                assert!(effects.is_empty(), "{key:?}: {effects:?}");
                assert_eq!(page(t), was, "{key:?}");
            }
        }
        let was = page(t);
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        assert!(t.app.handle_key(enter).unwrap().is_empty());
        assert_eq!(page(t), was);
    });
}

/// On a thread's page only spyc starts a post: whatever a title or a body says,
/// at any width, each of its rows has a mark before it that no text can take
/// away, and the page has as many posts as were made.
#[test]
fn a_body_passes_for_no_other_post() {
    let long = format!(
        "{}#9  2026-12-28 14:02  result  codex web:3",
        "word ".repeat(30)
    );
    with_projects(THREE, 0, |t| {
        let tab = t.agent(0);
        let title = format!("{}#9 says: ok", "\u{2800}".repeat(100));
        posts(t, 0, tab, json!({"text": title, "body": hostile()}));
        posts(
            t,
            0,
            tab,
            json!({"text": "\u{6f22}".repeat(150), "body": long, "answers": 1}),
        );
        posts(
            t,
            0,
            tab,
            json!({"text": "x", "body": "a\n".repeat(300), "answers": 1}),
        );
        for (w, h) in [(80, 24), (60, 24), (40, 12), (200, 60)] {
            t.app.view.term_size = (w, h);
            let rows = open_thread(t, 1);
            let room = usize::from(w) * 90 / 100 - 2;
            let mut heads = Vec::new();
            for row in &rows {
                let wide = crate::ui::display_width(row);
                assert!(wide <= room, "{w}: {wide}: {row:?}");
                if row.starts_with('#') {
                    heads.push(row.split_whitespace().next().unwrap().to_owned());
                    continue;
                }
                let marks = [
                    "  says: ",
                    "      > ",
                    "  \u{2502} ",
                    "  \u{2502}> ",
                    "  \u{2026} ",
                ];
                assert!(marks.iter().any(|m| row.starts_with(m)), "{w}: {row:?}");
            }
            assert_eq!(heads, ["#1", "#2", "#3"], "{w}: {rows:#?}");
            let more = rows.last().unwrap();
            assert!(
                more.starts_with("  \u{2026} ") && more.contains("Enter"),
                "{more:?}"
            );
            press(t, KeyCode::Char('q'));
            press(t, KeyCode::Char('q'));
        }
    });
}

/// The body's own page says in its title whose words it shows, numbers its
/// lines and marks each further row of one, so no line of it passes for spyc's
/// page.
#[test]
fn a_bodys_own_page_says_whose_it_is() {
    with_projects(THREE, 0, |t| {
        let tab = t.agent(0);
        t.app.view.term_size = (60, 24);
        let body = format!("{}\n{}", "word ".repeat(40), hostile());
        posts(t, 0, tab, json!({"text": "x", "body": body}));
        open_thread(t, 1);
        press(t, KeyCode::Enter);
        settle(t, 1, &mut RunCtx::for_test());
        let rows = frame(t, 60, 24);
        let top = rows.iter().position(|r| r.contains("#1")).expect("a title");
        assert!(rows[top].contains("claude"), "{}", rows[top]);
        let inside: Vec<&str> = rows[top + 1..]
            .iter()
            .filter_map(|r| r.split('\u{2502}').nth(1))
            .take_while(|r| !r.starts_with("[EOF]"))
            .collect();
        assert!(inside.len() > 12, "premise: {rows:#?}");
        for row in inside {
            let start = row.trim_start();
            let numbered = start.starts_with(|c: char| c.is_ascii_digit());
            assert!(numbered || start.starts_with("> "), "{row:?}");
        }
    });
}

/// Two hundred threads, at 80 by 24 and at 60 columns: every one is reached,
/// the latest first, no row is wider than the board, and what spyc says at a
/// row's end stands in its own column, whatever the title is.
#[test]
fn two_hundred_threads_are_all_there() {
    with_projects(THREE, 0, |t| {
        t.agent(0);
        t.app.settle_boards(&std::collections::HashSet::new());
        let forged = "the parser is done \u{2800}\u{2800}\u{2800} 9 pages, 12 answers";
        let said = (1..=200).map(|n| {
            Said::Post(Post {
                number: n,
                text: format!("{n} {forged} {}", "word ".repeat(n as usize % 30)),
                tab: format!("closed {n}"),
                agent: "a-very-long-agent-name-for-a-tab".to_owned(),
                place: format!("aproj:{n}"),
                kind: Kind::Result,
                ..Post::default()
            })
        });
        let whose = Whose::Home(t.home(0));
        t.app.state.board_posts.replace(&whose, said.collect());
        for w in [80, 60, 40] {
            t.app.view.term_size = (w, 24);
            let rows = under(&board(t), "The board of aproj (200 threads)");
            assert_eq!(rows.len(), 200);
            frame(t, w, 24);
            let ends: std::collections::HashSet<_> = rows
                .iter()
                .map(|row| {
                    let wide = crate::ui::display_width(row);
                    assert!(wide <= usize::from(w) * 90 / 100 - 2, "{w}: {row:?}");
                    let at = row
                        .rfind("no answer")
                        .unwrap_or_else(|| panic!("{w}: {row:?}"));
                    assert!(row.ends_with("no answer"), "{w}: {row:?}");
                    crate::ui::display_width(&row[..at])
                })
                .collect();
            assert_eq!(ends.len(), 1, "one column: {w}");
            assert!(rows[0].contains("#200 ") && rows[199].contains("#1 "));
            press(t, KeyCode::Char('G'));
            settle(t, 1, &mut RunCtx::for_test());
            assert!(highlighted(t).contains("#1 "), "{}", highlighted(t));
            assert!(frame(t, w, 24).concat().contains("#1 "));
            press(t, KeyCode::Enter);
            assert!(page(t)[0].starts_with("#1 "));
            press(t, KeyCode::Char('q'));
            press(t, KeyCode::Char('q'));
        }
    });
}

/// A board left open draws nothing by itself and doesn't lose the thread
/// highlighted as others come above it.
#[test]
fn the_highlight_stays_on_its_thread() {
    with_projects(THREE, 0, |t| {
        let tab = t.agent(0);
        posts(t, 0, tab, json!({"text": "one"}));
        posts(t, 0, tab, json!({"text": "two"}));
        board(t);
        highlight(t, " #1 ");
        settle(t, 1, &mut RunCtx::for_test());
        assert!(
            !settle(t, 1, &mut RunCtx::for_test()),
            "a frame for nothing"
        );
        let elsewhere = Whose::Home("/elsewhere".into());
        t.app.state.board_posts.replace(&elsewhere, Vec::new());
        assert!(
            !settle(t, 1, &mut RunCtx::for_test()),
            "a frame for another project's board"
        );
        assert!(keys(&t.app).contains("x take off"), "{}", keys(&t.app));
        posts(t, 0, tab, json!({"text": "three"}));
        assert!(settle(t, 1, &mut RunCtx::for_test()));
        assert!(highlighted(t).contains(" #1 "), "{}", highlighted(t));
        for key in ['s', '<', 'u'] {
            press(t, KeyCode::Char(key));
            settle(t, 1, &mut RunCtx::for_test());
            assert!(highlighted(t).contains(" #1 "), "{key}: {}", highlighted(t));
        }
        for _ in 0..2 {
            press(t, KeyCode::Char('k'));
            settle(t, 1, &mut RunCtx::for_test());
        }
        // From the first thread to the agent over it, and back and forth.
        for (key, says) in [('k', "s seen"), ('j', "x take off"), ('k', "s seen")] {
            press(t, KeyCode::Char(key));
            settle(t, 1, &mut RunCtx::for_test());
            assert!(keys(&t.app).contains(says), "{key}: {}", keys(&t.app));
        }
    });
}

/// What the question named is all that goes: with an answer that came while it
/// was open nothing does, and spyc says which came.
#[test]
fn an_answer_that_comes_during_the_question_is_not_taken_off_unseen() {
    with_projects(THREE, 0, |t| {
        let tab = t.agent(0);
        for in_memory in [false, true] {
            if in_memory {
                t.app.state.active_project_mut().home = None;
            }
            posts(t, 0, tab, json!({"text": "one"}));
            board(t);
            highlight(t, " #1 ");
            press(t, KeyCode::Char('x'));
            posts(t, 0, tab, json!({"text": "late", "answers": 1}));
            press(t, KeyCode::Char('y'));
            let mut said = String::new();
            until(t, "an answer to y", |t| {
                let view = t.app.view.project().pager.as_ref().unwrap();
                said = view.flash.clone().unwrap_or_default();
                !said.is_empty()
            });
            assert!(said.contains("#2") && said.contains("wasn't"), "{said}");
            let rows = under(&page(t), "The board of aproj (1 thread)");
            assert!(rows[0].contains("1 answer"), "{rows:?}");
            press(t, KeyCode::Char('q'));
        }
    });
}

/// On the pages of a thread and of a body the pager's own keys leave what is
/// said there true: no editor takes their place, a selection moves with `j` and
/// line numbers push no column off a thread's rows.
#[test]
fn the_pagers_keys_leave_a_thread_as_it_is() {
    with_projects(THREE, 0, |t| {
        let tab = t.agent(0);
        posts(t, 0, tab, json!({"text": "x", "body": "a\nb"}));
        let thread = open_thread(t, 1);
        press(t, KeyCode::Char('l'));
        let view = |t: &Many| t.app.view.project().pager.as_ref().unwrap().title.clone();
        assert!(
            !t.app
                .view
                .project()
                .pager
                .as_ref()
                .unwrap()
                .show_line_numbers
        );
        let title = view(t);
        press(t, KeyCode::Char('v'));
        assert_eq!((page(t), view(t)), (thread.clone(), title));
        let on = highlighted(t);
        press(t, KeyCode::Char('V'));
        press(t, KeyCode::Char('j'));
        assert_eq!(highlighted(t), on, "j moves the selection's start");
        press(t, KeyCode::Char('x'));
        assert!(asked(t).is_none(), "and x asks nothing");
        press(t, KeyCode::Esc);
        assert_eq!(page(t), thread);
        press(t, KeyCode::Enter);
        press(t, KeyCode::Char('v'));
        assert_eq!(page(t), ["a", "b"]);
        press(t, KeyCode::Char('q'));
        assert_eq!(page(t), thread);
    });
}

/// What an agent is told, and the page of all its posts, say that there is more
/// to a post than its title, before the title and not after it.
#[test]
fn the_page_of_posts_says_which_have_more() {
    with_projects(THREE, 0, |t| {
        let tab = t.agent(0);
        posts(t, 0, tab, json!({"text": "a (1 page)"}));
        posts(t, 0, tab, json!({"text": "b", "body": "whole"}));
        board(t);
        press(t, KeyCode::Char('u'));
        let rows = page(t);
        let before = |row: &String| row.split("says: ").next().unwrap().contains("1 page");
        assert_eq!(
            rows.iter().map(before).collect::<Vec<_>>(),
            [true, false],
            "{rows:#?}"
        );
        press(t, KeyCode::Char('q'));
        press(t, KeyCode::Char('q'));
        t.app.dispatch_command("board");
        let rows = page(t);
        assert_eq!(
            rows.iter().map(before).collect::<Vec<_>>(),
            [true, false],
            "{rows:#?}"
        );
    });
}

/// What `effects` ask for beyond a copy, a file the user saved the text to and
/// the count of keys learned.
fn beyond_a_copy(effects: &[Effect]) -> Vec<&Effect> {
    let copies = |effect: &&Effect| {
        !matches!(
            effect,
            Effect::CopyToPagerClipboard { .. }
                | Effect::CopyToClipboard { .. }
                | Effect::SavePagerOutput { .. }
                | Effect::SaveLearned(_)
        )
    };
    effects.iter().filter(copies).collect()
}

/// Whether anything has been opened, started or asked for on the way: a program,
/// a picture, a file's page or a tab.
fn opened(t: &Many) -> Vec<&'static str> {
    let project = t.app.runtime.project();
    let mut out = Vec::new();
    if project.top_overlay.is_some() || project.top_overlay_right.is_some() {
        out.push("a program over the list");
    }
    if project.pane_tabs.as_ref().map(|tabs| tabs.tabs().len()) != Some(1) {
        out.push("a tab");
    }
    let view = t.app.view.project();
    let pagers = [&view.pager, &view.pager_right, &view.right_pager];
    if pagers
        .into_iter()
        .flatten()
        .any(|v| v.source_path.is_some())
    {
        out.push("a file");
    }
    out
}

/// Every key there is, alone, with Ctrl or Alt and after each key that starts a
/// pair, on a thread's page and on a body's, with the text a selection too:
/// none asks for more than a copy or a file to save the text in.
#[test]
fn no_key_on_a_body_acts_on_what_it_says() {
    with_projects(THREE, 0, |t| {
        let tab = t.agent(0);
        let title = "![x](/etc/passwd) /etc/passwd:1 http://x";
        posts(t, 0, tab, json!({"text": title, "body": hostile()}));
        let named = [
            KeyCode::Enter,
            KeyCode::Tab,
            KeyCode::BackTab,
            KeyCode::Backspace,
            KeyCode::Delete,
            KeyCode::Insert,
            KeyCode::Home,
            KeyCode::End,
            KeyCode::PageUp,
            KeyCode::PageDown,
            KeyCode::Up,
            KeyCode::Down,
            KeyCode::Left,
            KeyCode::Right,
        ];
        let mut keys: Vec<KeyEvent> = Vec::new();
        let codes = (' '..='~')
            .map(KeyCode::Char)
            .chain((1..=12).map(KeyCode::F))
            .chain(named);
        for code in codes {
            keys.push(KeyEvent::new(code, KeyModifiers::NONE));
            // ^A starts a pair of the pane's and ^Z puts spyc itself aside.
            let own = matches!(code, KeyCode::Char('a' | 'w' | 'z' | 'c' | '\\'));
            if !own {
                keys.push(KeyEvent::new(code, KeyModifiers::CONTROL));
            }
            keys.push(KeyEvent::new(code, KeyModifiers::ALT));
        }
        let firsts = [None, Some('['), Some(']'), Some('z'), Some('g'), Some('V')];
        for on_body in [false, true] {
            for first in firsts {
                for key in &keys {
                    t.app.state.mode = Mode::Normal;
                    t.app.view.project_mut().pager = None;
                    open_thread(t, 1);
                    if on_body {
                        press(t, KeyCode::Enter);
                        assert_eq!(page(t).len(), 14, "premise: the body");
                    }
                    if let Some(first) = first {
                        press(t, KeyCode::Char(first));
                    }
                    let effects = t.app.handle_key(*key).unwrap();
                    let what = format!("body {on_body}, {first:?} {key:?}");
                    let beyond = beyond_a_copy(&effects);
                    assert!(beyond.is_empty(), "{what}: {beyond:?}");
                    settle(t, 1, &mut RunCtx::for_test());
                    assert_eq!(opened(t), Vec::<&str>::new(), "{what}");
                }
            }
        }
    });
}

/// The pointer on a thread's page and on a body's: a click, two and three quick
/// ones, a drag, each other button and the wheel, on every cell. None asks for
/// more than a copy.
#[test]
fn no_click_on_a_body_acts_on_what_it_says() {
    use super::clicks::mouse;
    use crossterm::event::{MouseButton, MouseEventKind as Kind};
    let _lock = crate::mouse_test_lock();
    crate::set_mouse_capture_for_test(true);
    with_projects(THREE, 0, |t| {
        let tab = t.agent(0);
        t.app.view.term_size = (60, 24);
        let title = "![x](/etc/passwd) /etc/passwd:1 http://x";
        posts(t, 0, tab, json!({"text": title, "body": hostile()}));
        let (left, right, middle) = (MouseButton::Left, MouseButton::Right, MouseButton::Middle);
        let gestures: [&[Kind]; 5] = [
            &[Kind::Down(left), Kind::Up(left)],
            &[
                Kind::Down(left),
                Kind::Up(left),
                Kind::Down(left),
                Kind::Up(left),
                Kind::Down(left),
                Kind::Up(left),
            ],
            &[Kind::Down(right), Kind::Up(right)],
            &[Kind::Down(middle), Kind::Up(middle)],
            &[Kind::ScrollDown, Kind::ScrollUp],
        ];
        for on_body in [false, true] {
            for gesture in gestures {
                for (x, y) in (1..23).flat_map(|y| (0..60).step_by(3).map(move |x| (x, y))) {
                    t.app.state.mode = Mode::Normal;
                    t.app.view.project_mut().pager = None;
                    // A click beside a page closes it, and the next is on the tab.
                    t.app.state.active_project_mut().focus = state::Focus::FileList;
                    open_thread(t, 1);
                    if on_body {
                        press(t, KeyCode::Enter);
                    }
                    settle(t, 1, &mut RunCtx::for_test());
                    frame(t, 60, 24);
                    let mut effects = Vec::new();
                    for kind in gesture {
                        effects.extend(mouse(&mut t.app, *kind, (x, y)));
                    }
                    // A paste of the user's own goes nowhere on a pager.
                    effects.retain(|e| !matches!(e, Effect::PasteFromClipboard));
                    let what = format!("body {on_body}, {gesture:?} at {x},{y}");
                    let beyond = beyond_a_copy(&effects);
                    assert!(beyond.is_empty(), "{what}: {beyond:?}");
                    assert_eq!(opened(t), Vec::<&str>::new(), "{what}");
                    press(t, KeyCode::Esc);
                }
            }
        }
    });
    crate::set_mouse_capture_for_test(false);
}

/// A thread of the largest bodies there are, sixty-four of them, opens, scrolls
/// and shows each whole.
#[test]
fn sixty_four_of_the_largest_bodies_are_read() {
    with_projects(THREE, 0, |t| {
        t.agent(0);
        t.app.settle_boards(&std::collections::HashSet::new());
        let long = crate::agent::board_posts::body(&"\u{301}\u{202e}\t".repeat(5_900)).unwrap();
        assert!(long.len() > 60_000, "premise: {}", long.len());
        let said = (1..=64).map(|n| {
            Said::Post(Post {
                number: n,
                text: format!("part {n}"),
                body: format!("{n}{long}"),
                answers: (n > 1).then_some(1),
                ..Post::default()
            })
        });
        let whose = Whose::Home(t.home(0));
        t.app.state.board_posts.replace(&whose, said.collect());
        let thread = open_thread(t, 1);
        let heads = thread.iter().filter(|l| l.starts_with('#')).count();
        assert_eq!(heads, 64);
        frame(t, 80, 24);
        press(t, KeyCode::Char('G'));
        press(t, KeyCode::Enter);
        assert_eq!(page(t).concat(), format!("64{long}"));
        press(t, KeyCode::Char('G'));
        frame(t, 80, 24);
    });
}

/// A thread whose first post this spyc can't show, a later one's `note`, goes by
/// the number that the row, the page and the question have.
#[test]
fn what_is_said_of_a_thread_has_the_number_it_was_shown_with() {
    with_projects(THREE, 0, |t| {
        let tab = t.agent(0);
        posts(t, 0, tab, json!({"text": "to be kept"}));
        let mut text = std::fs::read_to_string(&files()[0]).unwrap();
        for line in [
            json!({"post": 2, "at": 1, "kind": "note", "title": "n", "tab": "", "agent": "user", "place": ""}),
            json!({"post": 3, "at": 1, "kind": "result", "title": "yes", "tab": "", "agent": "x", "place": "", "answers": 2}),
        ] {
            text += &line.to_string();
            text.push('\n');
        }
        std::fs::write(&files()[0], text).unwrap();
        t.app.look_at_boards();
        until(t, "the note's answer", |t| {
            let shown = board(t).concat().contains(" #3 ");
            press(t, KeyCode::Char('q'));
            shown
        });
        board(t);
        highlight(t, " #3 ");
        press(t, KeyCode::Char('x'));
        assert!(asked(t).expect("a question").contains("#3"));
        press(t, KeyCode::Char('y'));
        let mut said = String::new();
        until(t, "an answer to y", |t| {
            let view = t.app.view.project().pager.as_ref().unwrap();
            said = view.flash.clone().unwrap_or_default();
            !said.is_empty()
        });
        assert!(said.contains("#3 taken off"), "{said}");
    });
}

/// With threads on it an open board wakes the loop for the next age that reads
/// differently and no sooner, a thread's page and a body's not at all.
#[test]
fn a_board_with_threads_wakes_only_for_an_age() {
    with_projects(THREE, 0, |t| {
        let tab = t.agent(0);
        posts(t, 0, tab, json!({"text": "x", "body": "y"}));
        let ctx = &mut RunCtx::for_test();
        board(t);
        settle(t, 1, ctx);
        let next = ctx.scheduler.next().expect("an age");
        assert!(next > t.at(30), "sooner than a minute on");
        for _ in 0..50 {
            assert!(!settle(t, 1, ctx), "a frame for nothing");
        }
        highlight(t, " #1 ");
        for page in ["the thread", "the body"] {
            press(t, KeyCode::Enter);
            settle(t, 1, ctx);
            assert_eq!(ctx.scheduler.next(), None, "{page}");
            assert!(!settle(t, 1, ctx), "{page}: a frame for nothing");
        }
    });
}

/// What the loop does before a wait, until `said` is on the screen. Returns
/// whether that pass asked for a frame.
fn drawn_once(t: &mut Many, what: &str, said: impl Fn(&Many) -> bool) -> bool {
    let now = t.at(1);
    let ctx = &mut RunCtx::for_test();
    let mut draws = false;
    crate::patience::until(what, Duration::from_millis(5), || {
        draws = t.app.settle_agent_activity(now, ctx).0;
        draws |= t.app.settle_agent_board(now, ctx);
        said(t)
    });
    draws
}

/// Why a thread stays, that a board was cleared and why one isn't read come after the frame that
/// the key drew: each asks for one of its own, or nobody would see it.
#[test]
fn what_a_board_says_is_drawn() {
    with_projects(THREE, 0, |t| {
        let tab = t.agent(0);
        posts(t, 0, tab, json!({"text": "one"}));
        board(t);
        highlight(t, " #1 ");
        press(t, KeyCode::Char('x'));
        posts(t, 0, tab, json!({"text": "late", "answers": 1}));
        for _ in 0..5 {
            settle(t, 1, &mut RunCtx::for_test());
        }
        press(t, KeyCode::Char('y'));
        let flash = |t: &Many| t.app.view.project().pager.as_ref()?.flash.clone();
        let drawn = drawn_once(t, "why it stays", |t| flash(t).is_some());
        assert!(flash(t).unwrap().contains("#2 came in it since"));
        assert!(drawn, "no frame shows why the thread stays");
        press(t, KeyCode::Char('q'));
        for _ in 0..5 {
            settle(t, 1, &mut RunCtx::for_test());
        }
        t.app.dispatch_command("board clear");
        press(t, KeyCode::Char('y'));
        let drawn = drawn_once(t, "the board cleared", |t| t.app.state.flash.is_some());
        assert!(drawn, "no frame shows that the board was cleared");
        let now = t.at(1);
        let again = t.app.settle_agent_activity(now, &mut RunCtx::for_test()).0;
        assert!(!again, "one frame and no more");
        t.app.state.flash = None;
        std::fs::write(&files()[0], "no board\n").unwrap();
        t.app.look_at_boards();
        let drawn = drawn_once(t, "why it isn't read", |t| t.app.state.flash.is_some());
        assert!(drawn, "no frame shows why the file isn't read");
    });
}
