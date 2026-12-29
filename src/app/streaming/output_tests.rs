//! What a pager shows of a program's output, against the same bytes parsed
//! whole (`buffer_to_lines`), and what it costs to get there.

use std::time::Duration;

use ratatui::text::Line;

use crate::app::pager_handler::PagerAction;
use crate::app::pager_history::{Room, with_room};
use crate::app::util::buffer_to_lines;
use crate::app::{App, TaskStatus};
use crate::pane::jar::test_dir::TestDir;
use crate::pane::output_tail::OutputTail;
use crate::patience::Patience;
use crate::ui::ansi_lines::parsed_in_tests::during as ansi_bytes_parsed_during;
use crate::ui::pager::{Output, PagerView, StartShown, VisualKind};

const MIB: usize = 1_048_576;

/// `pieces` as a pager has them once each has come.
fn as_it_comes<'a>(pieces: impl IntoIterator<Item = &'a [u8]>) -> Vec<Line<'static>> {
    let mut view = PagerView::new_plain("", Vec::new());
    // As a capture's has before anything is printed.
    view.output = Some(Output::default());
    let mut tail = OutputTail::default();
    for piece in pieces {
        tail.extend_from_slice(piece);
        view.read_output(&tail);
    }
    view.finish_output();
    view.lines.into()
}

/// Colours over line ends, a `\r` over a coloured line, `\r\r\n`, control
/// bytes, escapes that aren't colours, titles, text that isn't UTF-8 and no
/// last line end.
const OUTPUTS: &[&[u8]] = &[
    b"\x1b[1;32m  Compiling\x1b[0m spyc\r\nplain\r\n",
    b"\x1b[31mred\nstill red\r\n\nand here\x1b[m not\n",
    b"\x1b[38;5;208;48;2;10;20;30;3;4;9mall of it\nover the line end\x1b[22;39mless",
    b"18%\r\x1b[33m50%\r100%\r\nafter it",
    b"\x1b[32mgreen\nprogress \x1b[31mred\rback to green\nand on",
    b"over nothing\r\x07\nnext",
    b"debug1: Connecting\r\r\ndebug1: connect\r\r\n",
    b"a\x1b[0mb\x1b[1m\x1b[31mc\x1b[?25hd\x1b(Be\x1b7f\x1b=g",
    b"\x1b]0;a title\x07swallowed\x1b[31mred\x1b]8;;http://x\x1b\\link\x1b]8;;\x1b\\\n",
    b"cut short: \x1b[31\nand \x1b\nand \x1b(\nand \x1b  \nthen",
    b"\x1b[1~x\x1b[;my\x1b[38;5mz\x1b[999mw\x1b[\x1b[31mv\n",
    b"\x1b[91;103mbright\x1b[7;8;5;6;2mmarks\x1b[24;27;28;25;29;23;49mnone\n",
    "caf\u{e9} \u{1f980}\x1b[35m \u{65e5}\u{672c}\r\n\u{65e5}".as_bytes(),
    b"\x1b[36mgood\x1b[31mbad \xff here\x1b[32mlost\nwhat colour",
    b"text \xe2\x82\nnext \xe2\x82",
    b"\r\n\r\r\n\n\r",
    b"tail\r",
    b"tail\x1b[3",
    b"",
];

#[test]
fn output_cut_at_every_place_is_as_parsed_whole() {
    for output in OUTPUTS {
        let whole = buffer_to_lines(output);
        for cut in 0..=output.len() {
            let pieces = [&output[..cut], &output[cut..]];
            assert_eq!(as_it_comes(pieces), whole, "{output:?} cut at {cut}");
        }
        for size in 1..=5 {
            assert_eq!(as_it_comes(output.chunks(size)), whole, "{output:?} {size}");
        }
    }
}

/// Every prefix is what a command that printed no more would leave.
#[test]
fn output_that_ends_anywhere_is_as_parsed_whole() {
    for output in OUTPUTS {
        for end in 0..=output.len() {
            let output = &output[..end];
            let whole = buffer_to_lines(output);
            assert_eq!(as_it_comes(output.chunks(1)), whole, "{output:?}");
        }
    }
}

#[test]
fn made_up_output_in_uneven_pieces_is_as_parsed_whole() {
    const PARTS: &[&[u8]] = &[
        b"text",
        b" more words ",
        b"\n",
        b"\r\n",
        b"\r\r\n",
        b"\r",
        b"\x1b[31m",
        b"\x1b[1;44m",
        b"\x1b[0m",
        b"\x1b[38;2;1;2;3m",
        b"\x1b[K",
        b"\x1b[",
        b"\x1b",
        b"\x1b]0;t",
        b"\x07",
        b"\x1b\\",
        "\u{65e5}".as_bytes(),
        b"\xe6\x97",
        b"\xff",
        b"\t",
    ];
    let mut seed = 2827_u64;
    let mut next = |below: usize| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) as usize % below
    };
    for turn in 0..2_000 {
        let mut output = Vec::new();
        for _ in 0..next(40) {
            output.extend_from_slice(PARTS[next(PARTS.len())]);
        }
        let mut pieces = Vec::new();
        let mut rest = output.as_slice();
        while !rest.is_empty() {
            let (piece, after) = rest.split_at(rest.len().min(1 + next(9)));
            pieces.push(piece);
            rest = after;
        }
        let whole = buffer_to_lines(&output);
        assert_eq!(as_it_comes(pieces), whole, "turn {turn}: {output:?}");
    }
}

/// The author's own output for the parser, at the sizes they cut it to.
#[test]
fn incremental_ansi_lines_matches_buffer_to_lines_at_every_chunk_split() {
    let corpus = concat!(
        "\x1b[1;32m   Compiling\x1b[0m spyc v3.1.0\r\n",
        "debug1: Connecting\r\r\n",
        "Counting: 18%\rCounting: 50%\rCounting: 100%\r\n",
        "\x1b[38;5;208;48;2;10;20;30;3;4mstyled line one\n",
        "continues same style across newline\r\n",
        "back to \x1b[0mplain\x07\x08text\r\n",
        "\n",
        "trailing overwrite\rfresh tail\r",
    )
    .as_bytes();
    let expected = buffer_to_lines(corpus);
    for chunk_size in [1usize, 2, 3, 7, 19, 64, corpus.len()] {
        let got = as_it_comes(corpus.chunks(chunk_size));
        assert_eq!(got, expected, "chunk_size={chunk_size}");
    }
}

/// A view that shows the last `shows` bytes alone, once `output` has come in
/// pieces of `size`.
fn trimmed_view(output: &[u8], size: usize, shows: usize, start: Output) -> PagerView {
    let mut view = PagerView::new_plain("", Vec::new());
    view.output = Some(start.showing(shows));
    let mut tail = OutputTail::default();
    for piece in output.chunks(size) {
        tail.extend_from_slice(piece);
        view.read_output(&tail);
    }
    view
}

#[test]
fn incremental_ansi_lines_trims_head_at_cap_and_syncs_delta() {
    let lines: Vec<String> = (0..20).map(|i| format!("line_{i:02}")).collect();
    let output = lines.join("\n") + "\n";
    let view = trimmed_view(output.as_bytes(), 8, 40, Output::default());
    assert!(view.lines.len() < 20);
    assert_eq!(text(view.lines.back().unwrap()), "line_19");
}

/// Past the cap, wherever it falls in a colour, the lines shown are the last
/// ones of the whole output, with no fewer than its last bytes parsed alone
/// give. The start kept makes them the whole again.
///
/// A line that is over twice as long as what is shown while it has no end is
/// cut, by design and only when no start is kept: the test below has that.
#[test]
fn trimmed_at_the_cap_it_shows_the_last_lines_in_their_colours() {
    let output = b"\x1b[31mred\nred still\r\n\x1b[1;44mbold on blue\nand here\n\x1b[0mplain\nand\x1b[32m green\nlast";
    let whole = buffer_to_lines(output);
    let longest = output.split(|&b| b == b'\n').map(<[u8]>::len).max();
    let none_is_cut_from = longest.unwrap().div_ceil(2);
    for shows in 1..=output.len() {
        for size in [1, 3, 8, output.len()] {
            if shows >= none_is_cut_from {
                let view = trimmed_view(output, size, shows, Output::default());
                let shown = Vec::from(view.lines.clone());
                assert_eq!(shown, whole[whole.len() - shown.len()..], "{shows} {size}");
                let alone = buffer_to_lines(&output[output.len() - shows..]);
                assert!(shown.len() >= alone.len(), "{shows} {size}");
                // Its first line may start in the middle of an escape.
                let but_first = alone.len().saturating_sub(1);
                for (line, alone) in shown.iter().rev().zip(alone.iter().rev()).take(but_first) {
                    assert_eq!(text(line), text(alone), "{shows} {size}");
                }
            }

            let mut view = trimmed_view(output, size, shows, Output::kept_up_to(MIB, MIB));
            let trimmed = view.lines.len() < whole.len();
            let start = view.finish_output();
            assert_eq!(start == StartShown::Above, trimmed, "{shows} {size}");
            assert_eq!(Vec::from(view.lines), whole, "{shows} {size}");
        }
    }
}

/// A task's line with no end holds no more than twice what is shown.
#[test]
fn a_line_with_no_end_past_the_cap_keeps_its_last_text() {
    let output = "\x1b[31mab\u{e9}\x1b[32mcd".repeat(100);
    let view = trimmed_view(output.as_bytes(), 7, 40, Output::default());
    let shown = text(&view.lines[0]);
    assert!((14..=80).contains(&shown.len()), "{}", shown.len());
    assert!(text(&buffer_to_lines(output.as_bytes())[0]).ends_with(&shown));
    assert_eq!(view.lines.len(), 1);
}

/// An escape with no end costs what has come too, and not itself again at each
/// piece: 1 MB of one, then its end.
#[test]
fn an_escape_with_no_end_is_read_once() {
    for (start, more, end) in [
        ("\x1b[", "1;", "31mred"),
        ("\x1b", " ", "Btext"),
        ("\x1b]0;", "title ", "\x1b\\text"),
    ] {
        let output = start.to_owned() + &more.repeat(MIB / more.len()) + end;
        let mut lines = Vec::new();
        let parsed = ansi_bytes_parsed_during(|| {
            lines = as_it_comes(output.as_bytes().chunks(8 * 1024));
        });
        assert_eq!(lines, buffer_to_lines(output.as_bytes()), "{start:?}");
        assert!(parsed <= output.len() * 3, "{start:?}: {parsed}");
    }
}

/// A task that prints an escape with no end holds no more of it than of text.
#[test]
fn an_escape_with_no_end_past_the_cap_is_let_go_of() {
    let output = "\x1b[".to_owned() + &"1;".repeat(MIB);
    let view = trimmed_view(output.as_bytes(), 1024, 4096, Output::default());
    assert!(view.held() < 64 * 1024, "{}", view.held());
}

/// Lines are kept up to a number too, since a short one takes far more memory
/// than its bytes.
#[test]
fn no_more_lines_are_kept_than_the_limit() {
    let output = b"y\n".repeat(1_000);
    let mut view = trimmed_view(&output, 20, 40, Output::kept_up_to(MIB, 100));
    assert_eq!(view.finish_output(), StartShown::InsteadOfTheEnd);
    let lines = view.lines.len();
    assert!((100..=200).contains(&lines), "{lines}");
    assert!(view.lines.iter().all(|line| text(line) == "y"));
}

/// A command that prints nothing has one empty line above its end, as its
/// output parsed whole has.
#[test]
fn a_capture_that_prints_nothing_shows_an_empty_line() {
    with_app(|app| {
        app.start_landed_capture("true", "true", "true");
        until(app, "the capture to end", |app| {
            app.runtime.pending_capture.is_none()
        });
        let shown: Vec<String> = pager(app).lines.iter().map(text).collect();
        assert_eq!(shown, ["", "[EOF \u{2014} exit 0]"]);
    });
}

/// A line with no end, 1 MB of it, costs what has come and not the line again
/// at each piece.
#[test]
fn a_line_with_no_end_is_parsed_once() {
    let line = "\x1b[32mword \x1b[0mand more ".repeat(MIB / 23);
    let parsed = ansi_bytes_parsed_during(|| {
        let lines = as_it_comes(line.as_bytes().chunks(8 * 1024));
        assert_eq!(lines.len(), 1);
    });
    assert!(parsed <= line.len() * 2, "{parsed} for {}", line.len());
}

fn with_app(test: impl FnOnce(&mut App)) {
    let tmp = TestDir::new("so");
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("w");
        std::fs::create_dir(&dir).unwrap();
        test(&mut App::test_app_in_jars(dir, &tmp));
    });
}

fn text(line: &Line<'_>) -> String {
    line.spans.iter().map(|s| s.content.as_ref()).collect()
}

fn pager(app: &mut App) -> &mut PagerView {
    let view = app.view.project_mut().pager.as_mut();
    view.expect("a pager is open")
}

fn until(app: &mut App, what: &str, done: impl Fn(&mut App) -> bool) {
    let mut patience = Patience::new(what);
    while !done(app) {
        patience.tick(String::new);
        app.drain_pending_capture();
        app.drain_background_tasks();
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// How many lines [`large`] prints: some 1.4 MB.
const LINES: usize = 160_000;

/// A capture that has printed more than the live buffer holds, all of it
/// shown, and ends at the next [`finish`].
fn large(app: &mut App) {
    start(app, LINES);
}

fn start(app: &mut App, lines: usize) {
    use std::fmt::Write as _;
    let mut numbers = String::new();
    for n in 1..=lines {
        writeln!(numbers, "\x1b[3{}m{n}", n % 7).unwrap();
    }
    let dir = app.state.cur().listing.dir.clone();
    std::fs::write(dir.join("numbers"), numbers).unwrap();
    app.start_landed_capture("stty -echo; cat numbers; read -r go", "cat", "cat");
    pager(app).last_viewport_h.set(10);
    let last = lines.to_string();
    until(app, "the last number", |app| {
        pager(app).lines.back().is_some_and(|l| text(l) == last)
    });
}

fn finish(app: &mut App) {
    let capture = app.runtime.pending_capture.as_mut().expect("it runs");
    capture.host.write_all(b"\n").unwrap();
    until(app, "the capture to end", |app| {
        app.runtime.pending_capture.is_none()
    });
}

fn is_whole(view: &PagerView, end: &str) {
    assert_eq!(view.lines.len(), LINES + 1, "every line, and the end's");
    for (i, line) in view.lines.iter().take(LINES).enumerate() {
        assert_eq!(text(line), (i + 1).to_string());
    }
    assert_eq!(text(view.lines.back().unwrap()), end);
}

/// The start of a large capture is in its own pager, whichever project is in
/// view as it ends, and that project's own pager keeps its text and title.
#[test]
fn a_large_capture_ends_in_its_own_pager_from_another_project() {
    with_app(|app| {
        large(app);
        let first = app.state.active;
        let there = app.state.cur().listing.dir.join("b");
        std::fs::create_dir(&there).unwrap();
        let other = app.add_test_project(&there);
        app.switch_project(other);
        let mine = vec!["mine".to_string()];
        app.set_pager(PagerView::new_plain("other".to_string(), mine));
        finish(app);
        assert_eq!(pager(app).title, "other");
        assert_eq!(text(&pager(app).lines[0]), "mine");
        app.switch_project(first);
        assert_eq!(pager(app).title, "\u{2713} ! cat — exit 0");
        is_whole(pager(app), "[EOF — exit 0]");
    });
}

/// A capture whose project has closed ends all the same, in no pager.
#[test]
fn a_capture_with_no_pager_left_touches_no_other() {
    with_app(|app| {
        large(app);
        let mine = vec!["mine".to_string()];
        app.set_pager(PagerView::new_plain("other".to_string(), mine));
        finish(app);
        assert_eq!(pager(app).title, "other");
        assert_eq!(pager(app).lines.len(), 1);
    });
}

/// The start of a large capture is put above what there was, and what is
/// selected and searched for stays on its lines.
#[test]
fn a_large_captures_start_goes_above_what_is_selected_and_searched_for() {
    with_app(|app| {
        large(app);
        let view = pager(app);
        assert!(view.lines.len() < LINES, "premise: the start isn't shown");
        view.scroll = 500;
        let top = text(&view.lines[500]);
        view.begin_search();
        top.chars().for_each(|c| view.search_push_char(c));
        assert!(view.commit_search(10));
        view.scroll = 500;
        view.visual = Some(crate::ui::pager::VisualSelection {
            anchor: 502,
            cursor: 504,
            anchor_col: 0,
            cursor_col: 0,
            kind: VisualKind::Line,
        });
        let (from, to) = (text(&view.lines[502]), text(&view.lines[504]));
        finish(app);
        let view = pager(app);
        is_whole(view, "[EOF — exit 0]");
        let hit = view.current_match_line().expect("a hit");
        assert!(text(&view.lines[hit]).contains(&top), "the hit stays");
        let selected = view.visual.expect("the selection stays");
        assert_eq!(text(&view.lines[selected.anchor]), from);
        assert_eq!(text(&view.lines[selected.cursor]), to);
    });
}

/// A capture that ends shows its end, where its exit is said. No key or wheel
/// scrolls a running one: its view is off the end (`up`) once the terminal has
/// become shorter.
#[test]
fn a_capture_that_ends_shows_its_end() {
    for (lines, up) in [(LINES, false), (LINES, true), (200, false), (200, true)] {
        with_app(|app| {
            start(app, lines);
            if up {
                pager(app).scroll = 3;
            }
            finish(app);
            let view = pager(app);
            assert_eq!(text(&view.lines[0]), "1");
            assert_eq!(
                view.scroll,
                view.scroll_max(10),
                "{lines} lines, scrolled up: {up}"
            );
        });
    }
}

/// From the moment a large capture can be saved, what is saved is all of it.
#[test]
fn a_large_capture_that_can_be_saved_is_whole() {
    with_app(|app| {
        large(app);
        assert!(!pager(app).saveable, "nothing to save while it runs");
        // With the loop's channel there, as when spyc runs.
        let (wake, _woken) = std::sync::mpsc::channel();
        app.runtime.pane_wake_tx = Some(wake);
        finish(app);
        assert!(pager(app).saveable);
        is_whole(pager(app), "[EOF — exit 0]");
        assert!(pager(app).save_content().starts_with("1\n2\n3\n"));
    });
}

/// A task nobody looks at isn't parsed. Its viewer has what the buffer parsed
/// whole gives, as it opens, as more comes and as it ends.
#[test]
fn a_task_is_parsed_once_someone_looks() {
    with_app(|app| {
        app.start_landed_capture("stty -echo; cat; echo last", "cat", "cat");
        app.background_capture();
        let task = |app: &mut App| -> Vec<Line<'static>> {
            buffer_to_lines(&app.runtime.background_tasks.tasks[0].buffer)
        };
        let send = |app: &mut App, bytes: &[u8], ends: &str| {
            let host = &mut app.runtime.background_tasks.tasks[0].host;
            host.write_all(bytes).unwrap();
            until(app, ends, |app| {
                task(app).last().is_some_and(|line| text(line) == ends)
            });
        };
        let parsed = ansi_bytes_parsed_during(|| {
            app.runtime.background_tasks.tasks[0]
                .host
                .write_all(b"\x1b[31mone\n\x1b[31mtwo\n")
                .unwrap();
            until(app, "two", |app| {
                let task = &app.runtime.background_tasks.tasks[0];
                String::from_utf8_lossy(&task.buffer).contains("two")
            });
        });
        assert_eq!(parsed, 0, "nobody looks");

        app.open_task_viewer(None);
        assert_eq!(Vec::from(pager(app).lines.clone()), task(app));
        for (bytes, ends) in [
            (&b"thr\x1b[32mee\n"[..], "three"),
            (b"\x1b[0mfour\n", "four"),
        ] {
            send(app, bytes, ends);
            assert!(app.refresh_task_viewer());
            assert_eq!(Vec::from(pager(app).lines.clone()), task(app));
        }
        let host = &mut app.runtime.background_tasks.tasks[0].host;
        host.write_all(b"\x04").unwrap();
        until(app, "the task to end", |app| {
            !matches!(
                app.runtime.background_tasks.tasks[0].status,
                TaskStatus::Running
            )
        });
        assert!(app.refresh_task_viewer());
        let mut shown = Vec::from(pager(app).lines.clone());
        assert!(text(&shown.pop().unwrap()).starts_with("[EOF — exit 0 ("));
        assert_eq!(shown, task(app));
    });
}

/// One interrupted past its limit has its start in place of what was shown: the
/// view goes to where that is said.
#[test]
fn a_capture_interrupted_past_its_limit_shows_that_its_tail_is_omitted() {
    with_app(|app| {
        app.start_landed_capture("stty -echo; seq 1 200; read -r go", "seq", "seq");
        let view = pager(app);
        view.output = Some(Output::kept_up_to(100, MIB).showing(40));
        view.last_viewport_h.set(10);
        until(app, "the last number", |app| {
            pager(app).lines.back().is_some_and(|l| text(l) == "200")
        });
        app.apply_pager_action(PagerAction::Kill);
        let view = pager(app);
        assert_eq!(text(&view.lines[0]), "1");
        assert_eq!(
            text(view.lines.back().unwrap()),
            "[EOF \u{2014} capture exceeded 64 MiB \u{2014} tail omitted]"
        );
        assert!(view.scroll_max(10) > 0, "premise: more than a screen");
        assert_eq!(view.scroll, view.scroll_max(10));
    });
}

/// A large capture that is interrupted can be saved, so its start is there.
#[test]
fn an_interrupted_large_capture_has_its_start() {
    with_app(|app| {
        large(app);
        app.apply_pager_action(PagerAction::Kill);
        let view = pager(app);
        assert!(view.saveable);
        assert_eq!(view.title, "\u{2717} ! cat — interrupted");
        assert_eq!(view.lines.len(), LINES);
        assert!(view.save_content().starts_with("1\n2\n3\n"));
    });
}

/// Numbers for made-up output, the same on every run (xorshift64*).
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 33) as usize % n
    }

    fn one_of<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.below(of.len())]
    }

    /// A colour code of any codes, some of them wrong.
    fn sgr(&mut self) -> Vec<u8> {
        let mut code = String::from("\x1b[");
        for i in 0..self.below(5) {
            if i > 0 {
                code.push(self.one_of(&[';', ';', ';', ';', ':']));
            }
            match self.below(8) {
                0 => code += &format!("38;2;{};{};7", self.below(300), self.below(9)),
                1 => code += &format!("48;5;{}", self.below(300)),
                2 => {}
                _ => code += &self.below(110).to_string(),
            }
        }
        code.push('m');
        code.into_bytes()
    }

    /// One thing a program prints.
    fn thing(&mut self) -> Vec<u8> {
        const THINGS: &[&[u8]] = &[
            b"\n",
            b"\r\n",
            b"\r\r\n",
            b"\r",
            b"\t",
            b"\0",
            b"\x08",
            b"\x7f",
            b"\x0c",
            b" 42%\r 43%\r",
            b"\x1b]8;id=1;https://example.com/a?b=c\x07link\x1b]8;;\x07",
            b"\x1b]8;;file:///x\x1b\\link\x1b]8;;\x1b\\",
            b"\x1b]0;title with no end",
            b"\x1bP1$r0m\x1b\\",
            b"\x1b_Gi=1;AAAA\x1b\\",
            b"\x1b(B",
            b"\x1b)0",
            b"\x1b(0lqqk\x1b(B",
            b"\x1b*",
            b"\x1b%G",
            b"\x1b[2K",
            b"\x1b[1;1H",
            b"\x1b[10C",
            b"\x1b[?25l",
            b"\x1b[>4;2m",
            b"\x1b[3 q",
            b"\x1b[",
            b"\x1b",
            b"\x1b\x1b",
            b"\x1bM",
            b"\x1b\xe6\x97\xa5",
            "\u{65e5}\u{672c}\u{8a9e}".as_bytes(),
            "e\u{301}".as_bytes(),
            "\u{1f469}\u{200d}\u{1f680}\u{fe0f}".as_bytes(),
            b"\xf0\x9f\0\xa6\x80",
            b"\xe6",
            b"\xa5",
            b"\xff",
            b"\xc0\x80",
            b"\xed\xa0\x80",
            b"\x9b31m",
        ];
        match self.below(4) {
            0 => self.sgr(),
            1 => vec![self.one_of(b"abcm[]; "); 1 + self.below(4)],
            _ => self.one_of(THINGS).to_vec(),
        }
    }

    /// `output` in pieces of up to `most` bytes.
    fn cut<'a>(&mut self, mut output: &'a [u8], most: usize) -> Vec<&'a [u8]> {
        let mut pieces = Vec::new();
        while !output.is_empty() {
            let (piece, rest) = output.split_at(output.len().min(1 + self.below(most)));
            pieces.push(piece);
            output = rest;
        }
        pieces
    }
}

/// What a capture's view has at the end, of `pieces`, with only the lines of
/// the last `shows` bytes in it while it ran.
fn captured(pieces: &[&[u8]], shows: usize) -> Vec<Line<'static>> {
    let mut view = PagerView::new_plain("", Vec::new());
    view.output = Some(Output::kept_up_to(MIB, MIB).showing(shows));
    let mut tail = OutputTail::default();
    for piece in pieces {
        tail.extend_from_slice(piece);
        view.read_output(&tail);
    }
    view.finish_output();
    view.lines.into()
}

/// Output of the things programs print, right and wrong, and bytes in any
/// order of those that mean something: a capture shows what the whole parsed at
/// once does, wherever it was cut and however little was shown as it ran.
#[test]
fn anything_a_program_prints_is_shown_as_parsed_whole() {
    let mut dice = Dice(0x5b1c_2827);
    for turn in 0..60_000 {
        let output: Vec<u8> = if turn % 3 == 0 {
            let bytes = b"\x1b\x1b\x1b[[](;m31\r\r\n\n\0\t \\A\x07\xe6\x97\xa5\xff";
            (0..dice.below(16)).map(|_| dice.one_of(bytes)).collect()
        } else {
            (0..dice.below(24)).flat_map(|_| dice.thing()).collect()
        };
        let whole = buffer_to_lines(&output);
        let most = dice.one_of(&[1, 3, 12, 80]);
        let pieces = dice.cut(&output, most);
        let shows = dice.one_of(&[1, 7, 40, MIB]);
        let shown = captured(&pieces, shows);
        assert_eq!(shown, whole, "turn {turn}, {shows}: {pieces:?}");
    }
}

/// Another pager opens over the capture's, as a search that lands does.
fn put_in_history(app: &mut App) {
    let own = app.view.project_mut().pager.take().expect("its pager");
    app.view.project_mut().pager_history.push(own);
    app.set_pager(PagerView::new_plain("other", Vec::new()));
}

/// The capture's own pager gets its output and its end under a help page, and
/// in the history once another has taken its place.
#[test]
fn a_capture_ends_in_its_pager_under_a_help_and_in_the_history() {
    with_app(|app| {
        large(app);
        let covered = app.view.project_mut().pager.take().map(Box::new);
        app.set_pager(PagerView::new_plain("help", Vec::new()).over(covered));
        finish(app);
        assert_eq!(pager(app).title, "help");
        assert!(pager(app).lines.is_empty(), "the help is left alone");
        let own = pager(app).covered.as_deref_mut().expect("still there");
        assert_eq!(own.title, "\u{2713} ! cat \u{2014} exit 0");
        is_whole(own, "[EOF \u{2014} exit 0]");
    });
    with_app(|app| {
        large(app);
        put_in_history(app);
        finish(app);
        assert_eq!(pager(app).title, "other");
        assert!(pager(app).lines.is_empty(), "the other is left alone");
        let own = app.view.project_mut().pager_history.pop_back();
        is_whole(&own.expect("still there"), "[EOF \u{2014} exit 0]");
    });
}

/// A capture that goes on in the history is held to the limit on closed views
/// by what it has come to hold, not by what it had when it went there.
#[test]
fn a_capture_that_grows_in_the_history_is_counted_again() {
    let room = Room {
        all: MIB,
        small: 1024,
    };
    with_room(room, || {
        with_app(|app| {
            let dir = app.state.cur().listing.dir.clone();
            std::fs::write(dir.join("many"), b"y\n".repeat(50_000)).unwrap();
            app.start_landed_capture("stty -echo; echo one; read -r go; cat many", "cat", "cat");
            until(app, "one", |app| {
                pager(app).lines.iter().any(|l| text(l) == "one")
            });
            put_in_history(app);
            app.settle_closed_views();
            finish(app);
            app.settle_closed_views();
            let history = &mut app.view.project_mut().pager_history;
            let own = history.pop_back().expect("its row stays");
            assert!(own.held() <= MIB, "{} bytes are held", own.held());
        });
    });
}

/// A task's viewer has what its buffer parsed whole gives, opened before any
/// output, while it runs and after it, and when more came at once than the
/// buffer holds.
#[test]
fn a_task_viewer_has_its_output_whenever_it_is_opened() {
    with_app(|app| {
        let dir = app.state.cur().listing.dir.clone();
        let many = (0..200_000).map(|n| format!("\x1b[3{}m{n}\n", n % 8));
        std::fs::write(dir.join("many"), many.collect::<String>()).unwrap();
        let script = "stty -echo; read -r a; echo one; read -r b; cat many";
        app.start_landed_capture(script, "x", "x");
        app.background_capture();
        app.open_task_viewer(None);
        assert_eq!(pager(app).lines.len(), 0, "nothing has come");
        let go = |app: &mut App, ends: &str| {
            let host = &mut app.runtime.background_tasks.tasks[0].host;
            host.write_all(b"\n").unwrap();
            until(app, ends, |app| {
                let said = &app.runtime.background_tasks.tasks[0].buffer;
                said.trim_ascii_end().ends_with(ends.as_bytes())
            });
        };
        let whole = |app: &App| buffer_to_lines(&app.runtime.background_tasks.tasks[0].buffer);
        go(app, "one");
        app.refresh_task_viewer();
        let first = Vec::from(pager(app).lines.clone());
        assert_eq!(first, whole(app));
        app.open_task_viewer(None);
        assert_eq!(Vec::from(pager(app).lines.clone()), first, "opened again");
        go(app, "199999");
        until(app, "the task to end", |app| {
            let status = &app.runtime.background_tasks.tasks[0].status;
            !matches!(status, TaskStatus::Running)
        });
        app.refresh_task_viewer();
        let seen = Vec::from(pager(app).lines.clone());
        app.open_task_viewer(None);
        let after = Vec::from(pager(app).lines.clone());
        assert_eq!(seen, after, "watched, and opened after it");
        assert_eq!(after[..after.len() - 1], whole(app));
        assert!(text(after.last().unwrap()).starts_with("[EOF \u{2014} exit 0"));
    });
}
