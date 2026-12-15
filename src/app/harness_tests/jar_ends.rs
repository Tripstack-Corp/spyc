//! #1934: a `!` capture or a background task whose program's end isn't a
//! plain exit code says how it ended, as its tab would: its jar couldn't learn
//! the exit (`exit unknown`), a signal ended it (`signal 9`), or its jar was
//! lost (`jar lost`). None reads as `exit 1` or as success; an end with no
//! exit to show is a third state, `?` in lavender. The tasks' counts, the
//! status bar's `bg:` tag and the `A` overlay's, keep that state apart too,
//! and a task restored after its jar went says its jar was lost.

use super::jar_start::{built_jar, eventually, jar_app, jar_says, script, short_dir};
use super::*;
use crate::app::TaskStatus;
use std::path::{Path, PathBuf};

/// The pale red the divider draws a failed task in.
const ALARM: ratatui::style::Color = ratatui::style::Color::Rgb(0xF7, 0x76, 0x8E);

/// How the test's program ends.
#[derive(Debug, Clone, Copy)]
enum End {
    /// Its jar can't reap it (`SPYC_JAR_REAP_FAULT`), so can't learn how it
    /// ended.
    Unknown,
    /// It kills itself with `SIGKILL`.
    Signal,
    /// Its jar is killed under it.
    Lost,
}

impl End {
    /// The `spyc-jar` the program runs in.
    fn jar(self, dir: &Path) -> PathBuf {
        match self {
            Self::Unknown => script(
                dir,
                "reap-fault-jar",
                &format!(
                    "SPYC_JAR_REAP_FAULT=1 exec '{}' \"$@\"\n",
                    built_jar().display()
                ),
            ),
            Self::Signal | Self::Lost => built_jar(),
        }
    }

    /// The program: it notes its pid in `dir/pid`, reads a line, then ends
    /// as `self` says. The lost one waits on the line until its jar goes.
    fn program(self, dir: &Path) -> String {
        let pid = dir.join("pid");
        let then = match self {
            Self::Unknown => "; exit 3",
            Self::Signal => "; kill -KILL $$",
            Self::Lost => "",
        };
        format!("echo $$ > '{}'; read go{then}", pid.display())
    }

    /// The words its end reads as.
    const fn words(self) -> &'static str {
        match self {
            Self::Unknown => "exit unknown",
            Self::Signal => "signal 9",
            Self::Lost => "jar lost",
        }
    }

    /// The glyph its end shows: `✗` for a signal, `?` with no exit to show.
    const fn glyph(self) -> &'static str {
        match self {
            Self::Signal => "\u{2717}",
            Self::Unknown | Self::Lost => "?",
        }
    }

    /// The colour the divider draws its task's tag in.
    const fn tone(self, theme: &crate::ui::theme::Theme) -> ratatui::style::Color {
        match self {
            Self::Signal => ALARM,
            Self::Unknown | Self::Lost => theme.symlink,
        }
    }
}

/// The program's pid, once it has noted it.
fn noted(dir: &Path) -> Option<i32> {
    std::fs::read_to_string(dir.join("pid"))
        .ok()
        .filter(|s| s.ends_with('\n'))
        .and_then(|s| s.trim().parse().ok())
}

fn alive(pid: i32) -> bool {
    rustix::process::Pid::from_raw(pid)
        .is_some_and(|p| rustix::process::test_kill_process(p).is_ok())
}

/// The test's program, killed if the test fails while it still runs. Never
/// once the test passed, when it has ended and its pid may be anyone's.
struct EndIfOutlived<'a>(&'a Path);

impl Drop for EndIfOutlived<'_> {
    fn drop(&mut self) {
        if std::thread::panicking()
            && let Some(pid) = noted(self.0).filter(|p| alive(*p))
            && let Some(p) = rustix::process::Pid::from_raw(pid)
        {
            let _ = rustix::process::kill_process(p, rustix::process::Signal::KILL);
        }
    }
}

/// Land the capture's host as the loop's drain does, through
/// [`crate::patience`].
fn land(app: &mut App) {
    let mut patience = crate::patience::Patience::new("the capture's host to land");
    while !app
        .runtime
        .capture_starts
        .wait(std::time::Duration::from_millis(50))
    {
        patience.tick(|| "no host has landed".to_string());
    }
    assert!(app.apply_capture_starts());
}

/// Start `end`'s program as a capture in its jar, its jar's socket once its
/// program runs.
fn start(app: &mut App, dir: &Path, end: End) -> PathBuf {
    app.start_capture(&end.program(dir), "x", "x");
    land(app);
    let socket = app
        .runtime
        .pending_capture
        .as_ref()
        .and_then(|c| c.host.jar_socket())
        .expect("the capture runs in a jar")
        .to_path_buf();
    eventually("its program started", || noted(dir).is_some());
    socket
}

/// End the program as `end` says: the line it reads, written to `host`, or
/// its jar killed.
fn bring_about(end: End, socket: &Path, host: &mut crate::pane::pty_host::PtyHost) {
    match end {
        End::Unknown | End::Signal => host.write_all(b"go\r").unwrap(),
        End::Lost => kill_jar(socket),
    }
}

/// The pid of the jar at `socket`, as it says it.
fn jar_pid(socket: &Path) -> i32 {
    jar_says(socket, "pid")
        .and_then(|p| p.parse().ok())
        .expect("the jar says its pid")
}

/// Kill the jar at `socket` with `SIGKILL`.
fn kill_jar(socket: &Path) {
    rustix::process::kill_process(
        rustix::process::Pid::from_raw(jar_pid(socket)).unwrap(),
        rustix::process::Signal::KILL,
    )
    .unwrap();
}

/// `text` says how `end` ended: its words, never `exit 1` or success.
fn assert_reads(end: End, what: &str, text: &str) {
    assert!(!text.contains("exit 1"), "{what} says exit 1: {text:?}");
    assert!(
        !text.contains("exit 0") && !text.contains('\u{2713}'),
        "{what} says it succeeded: {text:?}"
    );
    assert!(
        text.contains(end.words()),
        "{what} doesn't say {:?}: {text:?}",
        end.words()
    );
}

/// The pager's title and its last line.
fn pager_title_and_last(app: &App) -> (String, String) {
    let view = app.view.project().pager.as_ref().expect("a pager is open");
    let last = view.lines.last().map_or_default(|l| {
        l.spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect::<String>()
    });
    (view.title.clone(), last)
}

/// A capture whose program ends as `end` says: its pager's title and its
/// EOF line say how, with `end`'s glyph.
fn a_capture_ends(end: End) {
    let dir = short_dir();
    let _program = EndIfOutlived(dir.path());
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(
            dir.path(),
            end.jar(dir.path()),
            crate::pane::jar::place::HOLD,
        );
        let socket = start(&mut app, dir.path(), end);
        bring_about(
            end,
            &socket,
            &mut app.runtime.pending_capture.as_mut().unwrap().host,
        );
        eventually("the capture finished", || {
            app.drain_pending_capture();
            app.runtime.pending_capture.is_none()
        });
        let (title, eof) = pager_title_and_last(&app);
        assert_reads(end, "the capture's title", &title);
        assert!(
            title.starts_with(end.glyph()),
            "the capture's title doesn't show {:?}: {title:?}",
            end.glyph()
        );
        assert!(
            eof.contains("EOF"),
            "premise: the last line is the EOF line: {eof:?}"
        );
        assert_reads(end, "the capture's EOF line", &eof);
    });
}

/// The task's tag on the divider, drawn under a pane tab: its glyph and its
/// colour.
fn task_tag(app: &mut App, dir: &Path, id: u32) -> (String, Option<ratatui::style::Color>) {
    let wake = app.make_pane_wake();
    let pane = crate::pane::Pane::spawn("cat", 24, 80, dir, &app.view.project().context_path, wake)
        .expect("spawn cat");
    let entry = crate::pane::tabs::TabEntry::new(
        pane,
        crate::pane::tabs::TabInfo::new("cat", dir.to_path_buf()),
    );
    app.runtime.project_mut().pane_tabs = Some(crate::pane::tabs::PaneTabs::new(entry));
    let (w, h) = (100, 30);
    app.view.term_size = (w, h);
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    let buf = terminal.backend().buffer();
    let id = id.to_string();
    for y in 0..h {
        let cells: Vec<&str> = (0..w)
            .map(|x| buf.cell((x, y)).map_or(" ", |c| c.symbol()))
            .collect();
        let row = cells.concat();
        let Some(at) = row.find(&format!(" [{id}")) else {
            continue;
        };
        let column = row[..at].chars().count() + 1;
        let glyph = cells[column + 1 + id.chars().count()].to_string();
        if cells.get(column + 2 + id.chars().count()) != Some(&"]") {
            continue;
        }
        let x = u16::try_from(column).unwrap();
        return (glyph, buf.cell((x, y)).and_then(|c| c.style().fg));
    }
    panic!("no tag for task #{id} on the screen");
}

/// Run `then` on a background task whose program has ended as `end` says,
/// with no pane open: the app, the test's directory and the task's id.
fn a_task_ended(end: End, then: impl FnOnce(&mut App, &Path, u32)) {
    let dir = short_dir();
    let _program = EndIfOutlived(dir.path());
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(
            dir.path(),
            end.jar(dir.path()),
            crate::pane::jar::place::HOLD,
        );
        let socket = start(&mut app, dir.path(), end);
        app.background_capture();
        let id = app.runtime.background_tasks.tasks[0].id;
        bring_about(
            end,
            &socket,
            &mut app.runtime.background_tasks.tasks[0].host,
        );
        finished(&mut app);
        then(&mut app, dir.path(), id);
    });
}

/// Wait for the app's first background task to finish.
fn finished(app: &mut App) {
    eventually("the task finished", || {
        app.drain_background_tasks();
        !matches!(
            app.runtime.background_tasks.tasks[0].status,
            TaskStatus::Running
        )
    });
}

/// Task `id`, which ended as `end` says: its finish flash, its viewer's and
/// its `:fg` pager's titles say how, with `end`'s glyph, and its divider tag
/// shows that glyph in `end`'s colour.
fn assert_task_reads(app: &mut App, dir: &Path, id: u32, end: End) {
    let flash = app.flash_text().unwrap_or_default().to_string();
    assert!(
        flash.contains(&format!("task #{id}")),
        "premise: the finish flash: {flash:?}"
    );
    assert_reads(end, "the finish flash", &flash);
    let viewer = App::build_task_viewer_for(id, &app.runtime.background_tasks.tasks[0]).title;
    assert_reads(end, "the task's viewer title", &viewer);
    assert!(
        viewer.starts_with(end.glyph()),
        "the task's viewer title doesn't show {:?}: {viewer:?}",
        end.glyph()
    );
    let (glyph, colour) = task_tag(app, dir, id);
    assert_eq!(glyph, end.glyph(), "the task's divider tag");
    assert_eq!(
        colour,
        Some(end.tone(&app.view.theme)),
        "the task's divider tag's colour"
    );
    app.foreground_task(Some(id));
    let (title, _) = pager_title_and_last(app);
    assert_reads(end, "the task's :fg title", &title);
    assert!(
        title.starts_with(end.glyph()),
        "the task's :fg title doesn't show {:?}: {title:?}",
        end.glyph()
    );
}

/// A background task whose program ends as `end` says reads as
/// [`assert_task_reads`] has it.
fn a_task_ends(end: End) {
    a_task_ended(end, |app, dir, id| assert_task_reads(app, dir, id, end));
}

/// The screen's rows, drawn at 160 by 30.
fn screen(app: &mut App) -> Vec<String> {
    let (w, h) = (160, 30);
    app.view.term_size = (w, h);
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    let buf = terminal.backend().buffer();
    (0..h)
        .map(|y| {
            (0..w)
                .map(|x| buf.cell((x, y)).map_or(" ", |c| c.symbol()))
                .collect()
        })
        .collect()
}

/// The `bg:` tag in the first of `rows` that `is_the_row` picks, up to the
/// space or bracket that ends it.
fn bg_tag(rows: &[String], what: &str, is_the_row: impl Fn(&str) -> bool) -> String {
    rows.iter()
        .filter(|r| is_the_row(r))
        .find_map(|r| {
            r.find("bg:").map(|at| {
                r[at..]
                    .split([']', ' '])
                    .next()
                    .unwrap_or_default()
                    .to_string()
            })
        })
        .unwrap_or_else(|| panic!("no bg: on {what}: {rows:#?}"))
}

#[test]
fn a_capture_whose_jar_couldnt_learn_its_exit_says_exit_unknown() {
    a_capture_ends(End::Unknown);
}

#[test]
fn a_capture_a_signal_ended_says_its_signal() {
    a_capture_ends(End::Signal);
}

#[test]
fn a_capture_whose_jar_was_lost_says_so() {
    a_capture_ends(End::Lost);
}

#[test]
fn a_task_whose_jar_couldnt_learn_its_exit_says_exit_unknown() {
    a_task_ends(End::Unknown);
}

#[test]
fn a_task_a_signal_ended_says_its_signal() {
    a_task_ends(End::Signal);
}

#[test]
fn a_task_whose_jar_was_lost_says_so() {
    a_task_ends(End::Lost);
}

/// With no pane open, the status bar's `bg:` tag counts a task whose jar
/// couldn't learn its exit under `?`, apart from the ones that succeeded
/// (`✓`) or failed (`✗`): the glyph and its number say so without colour.
#[test]
fn the_status_bar_counts_a_task_whose_exit_is_unknown_apart() {
    a_task_ended(End::Unknown, |app, _, _| {
        assert!(
            app.runtime.project().pane_tabs.is_none(),
            "premise: no pane, so the status bar carries the tasks"
        );
        let bg = bg_tag(&screen(app), "the status bar", |_| true);
        assert_eq!(
            bg, "bg:0\u{25cf}1?",
            "the status bar's tasks tag: no task runs, one ended with no exit to judge by"
        );
    });
}

/// The `A` overlay's `bg:` count keeps a task whose jar couldn't learn its
/// exit apart, under `?`, as the status bar does.
#[test]
fn the_activity_overlay_counts_a_task_whose_exit_is_unknown_apart() {
    a_task_ended(End::Unknown, |app, _, _| {
        app.view.show_activity = true;
        let bg = bg_tag(&screen(app), "the A overlay", |r| r.contains("/s last:"));
        assert_eq!(
            bg, "bg:0\u{25cf}1?",
            "the A overlay's tasks count: no task runs, one ended with no exit to judge by"
        );
    });
}

/// A task a session restores, whose jar went while no spyc held it, says its
/// jar was lost, as a tab taken back in the same case does: its program ran,
/// in the spyc before, so it never reads `not started`.
#[test]
fn a_restored_task_whose_jar_went_says_jar_lost() {
    let dir = short_dir();
    let _program = EndIfOutlived(dir.path());
    crate::state::with_state_root(dir.path(), || {
        let mut first = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let socket = start(&mut first, dir.path(), End::Lost);
        let saved = first.build_manifest().tasks;
        // As a crash of spyc leaves it: the jar and its program run on.
        let capture = first.runtime.pending_capture.take().unwrap();
        capture.host.sever_jar();
        std::mem::forget(capture);
        let process = crate::pane::jar::process_of(u32::try_from(jar_pid(&socket)).unwrap())
            .expect("the jar runs");
        kill_jar(&socket);
        eventually("the jar is gone", || !crate::pane::jar::runs(process));

        let mut second = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        second.restore_tasks(&saved);
        land(&mut second);
        finished(&mut second);
        let id = second.runtime.background_tasks.tasks[0].id;
        assert_task_reads(&mut second, dir.path(), id, End::Lost);
    });
}
