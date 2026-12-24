//! #1934: a `!` capture or a background task whose program's end isn't a
//! plain exit code says how it ended, as its tab would: its jar couldn't learn
//! the exit (`exit unknown`), a signal ended it (`signal 9`), or its jar was
//! lost (`jar lost`). None reads as `exit 1` or as success; an end with no
//! exit to show is a third state, `?` in lavender. The tasks' counts, the
//! status bar's `bg:` tag and the `A` overlay's, keep that state apart too,
//! drawn whole or not at all however narrow the terminal, and whatever the
//! `A` overlay covers. A task restored after its jar went says its jar was
//! lost, even once a spyc's sweep, the restoring one's or another's, has
//! looked at that jar's files; one whose jar runs on where the restore can't
//! find or reach it says that, never that the jar was lost, and a capture's
//! take-back names the capture. A tab taken back once its jar went says so, and promises no restart
//! that `^a R` refuses.

use super::jar_start::{
    built_jar, eventually, jar_app, jar_says, live_tab, script, short_dir, tabs,
};
use super::*;
use crate::app::TaskStatus;
use crate::fork_lock::Fork;
use std::path::{Path, PathBuf};

#[path = "jar_ends_kept_session.rs"]
mod kept_session;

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
    /// Its jar runs on, never looking at its socket within the test, while
    /// a restore can't find or reach it.
    Unreached,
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
            Self::Unreached => script(
                dir,
                "socket-unwatched-jar",
                &format!(
                    "SPYC_JAR_SOCKET_FIRST_CHECK_MS=3600000 SPYC_JAR_SOCKET_CHECK_MS=3600000 \
                     exec '{}' \"$@\"\n",
                    built_jar().display()
                ),
            ),
        }
    }

    /// The program: it notes its pid in `dir/pid`, reads a line, then ends
    /// as `self` says. The lost and the unreached ones wait on the line.
    fn program(self, dir: &Path) -> String {
        let pid = dir.join("pid");
        let then = match self {
            Self::Unknown => "; exit 3",
            Self::Signal => "; kill -KILL $$",
            Self::Lost | Self::Unreached => "",
        };
        format!("echo $$ > '{}'; read go{then}", pid.display())
    }

    /// The words its end reads as.
    const fn words(self) -> &'static str {
        match self {
            Self::Unknown => "exit unknown",
            Self::Signal => "signal 9",
            Self::Lost => "jar lost",
            Self::Unreached => "jar unreachable",
        }
    }

    /// The glyph its end shows: `✗` for a signal, `?` with no exit to show.
    const fn glyph(self) -> &'static str {
        match self {
            Self::Signal => "\u{2717}",
            Self::Unknown | Self::Lost | Self::Unreached => "?",
        }
    }

    /// The colour the divider draws its task's tag in.
    const fn tone(self, theme: &crate::ui::theme::Theme) -> ratatui::style::Color {
        match self {
            Self::Signal => ALARM,
            Self::Unknown | Self::Lost | Self::Unreached => theme.symlink,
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
    crate::running::runs(pid)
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
        End::Unreached => panic!("an unreached jar is a restore's, never brought about"),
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

/// #2480: a capture whose jar ended spyc's lease, its program then killed, is
/// taken back showing its end. Only a session's restore starts such a program
/// again.
#[test]
fn a_killed_capture_whose_jar_ended_its_lease_isnt_started_again() {
    let dir = short_dir();
    let _program = EndIfOutlived(dir.path());
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let starts = dir.path().join("starts");
        app.start_capture(
            &format!(
                "echo start >> '{}'; {}",
                starts.display(),
                End::Lost.program(dir.path())
            ),
            "x",
            "x",
        );
        land(&mut app);
        eventually("its program started", || noted(dir.path()).is_some());
        let capture = app.runtime.pending_capture.as_ref().unwrap();
        let socket = capture.host.jar_socket().unwrap().to_path_buf();
        // The loop doesn't look at the capture until the drain below, so its
        // jar has the exit before the take-back asks.
        capture.host.sever_jar();
        rustix::process::kill_process(
            rustix::process::Pid::from_raw(noted(dir.path()).unwrap()).unwrap(),
            rustix::process::Signal::KILL,
        )
        .unwrap();
        eventually("its jar keeps its program's exit", || {
            jar_says(&socket, "exit").as_deref() == Some("signal 9")
        });
        eventually("the capture is being taken back", || {
            app.drain_pending_capture();
            app.runtime
                .pending_capture
                .as_ref()
                .is_some_and(|c| c.jar_start.is_some())
        });
        land(&mut app);
        eventually("the capture finished", || {
            app.drain_pending_capture();
            app.runtime.pending_capture.is_none()
        });
        let (title, eof) = pager_title_and_last(&app);
        assert_reads(End::Signal, "the capture's title", &title);
        assert_reads(End::Signal, "the capture's EOF line", &eof);
        assert_eq!(
            std::fs::read_to_string(&starts).unwrap(),
            "start\n",
            "its program was started again"
        );
    });
}

/// The task's tag on the divider, drawn under a pane tab: its glyph and its
/// colour.
fn task_tag(app: &mut App, dir: &Path, id: u32) -> (String, Option<ratatui::style::Color>) {
    open_pane(app, dir);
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

/// Open a pane tab, a `cat` in `dir`, so the divider carries the tasks.
fn open_pane(app: &mut App, dir: &Path) {
    let wake = app.make_pane_wake();
    let pane = crate::pane::Pane::spawn("cat", 24, 80, dir, &app.view.project().context_path, wake)
        .expect("spawn cat");
    let entry = crate::pane::tabs::TabEntry::new(
        pane,
        crate::pane::tabs::TabInfo::new("cat", dir.to_path_buf()),
    );
    app.runtime.project_mut().pane_tabs = Some(crate::pane::tabs::PaneTabs::new(entry));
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
    screen_of(app, 160, 30)
}

/// The screen's rows, drawn at `w` by `h`.
fn screen_of(app: &mut App, w: u16, h: u16) -> Vec<String> {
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
    bg_in(rows, is_the_row).unwrap_or_else(|| panic!("no bg: on {what}: {rows:#?}"))
}

/// [`bg_tag`], or `None` when no row it picks has one.
fn bg_in(rows: &[String], is_the_row: impl Fn(&str) -> bool) -> Option<String> {
    rows.iter().filter(|r| is_the_row(r)).find_map(|r| {
        r.find("bg:").map(|at| {
            r[at..]
                .split([']', ' '])
                .next()
                .unwrap_or_default()
                .to_string()
        })
    })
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

/// The jar `jar` names and the program noted in `dir`, each ended with
/// `SIGKILL` as the test ends, however it ends, while it runs: a test that
/// leaves both running ends them itself.
struct EndJarAndProgram<'a> {
    jar: crate::pane::jar::JarProcess,
    dir: &'a Path,
}

impl Drop for EndJarAndProgram<'_> {
    fn drop(&mut self) {
        let program = noted(self.dir).filter(|p| alive(*p));
        let jar = i32::try_from(self.jar.pid)
            .ok()
            .filter(|_| crate::pane::jar::runs(self.jar));
        for pid in program.into_iter().chain(jar) {
            if let Some(p) = rustix::process::Pid::from_raw(pid) {
                let _ = rustix::process::kill_process(p, rustix::process::Signal::KILL);
            }
        }
    }
}

/// A task a session restores, whose jar runs on while the restore can't find
/// or reach it, says so: `jar unreachable`, `?`, never `jar lost` or `not
/// started`, since nothing shows that its jar ended. The scene is a logout
/// and a login on Linux, which empty the jar's socket directory and make it
/// again before the jar next looks at its socket: the socket and its lock file
/// are gone, the jar and its program run on.
#[test]
fn a_restored_task_whose_jar_runs_unreached_never_says_jar_lost() {
    use std::os::unix::fs::PermissionsExt;
    let dir = short_dir();
    let _program = EndIfOutlived(dir.path());
    crate::state::with_state_root(dir.path(), || {
        let binary = End::Unreached.jar(dir.path());
        let mut first = jar_app(dir.path(), binary.clone(), crate::pane::jar::place::HOLD);
        let socket = start(&mut first, dir.path(), End::Unreached);
        let saved = first.build_manifest().tasks;
        // As a crash of spyc leaves it: the jar and its program run on.
        let capture = first.runtime.pending_capture.take().unwrap();
        capture.host.sever_jar();
        std::mem::forget(capture);
        let jar = crate::pane::jar::process_of(u32::try_from(jar_pid(&socket)).unwrap())
            .expect("the jar runs");
        let _both = EndJarAndProgram {
            jar,
            dir: dir.path(),
        };
        let sockets = socket.parent().expect("the socket's directory");
        std::fs::remove_dir_all(sockets).unwrap();
        std::fs::create_dir(sockets).unwrap();
        std::fs::set_permissions(sockets, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(
            crate::pane::jar::place::socket_state(&socket),
            crate::pane::jar::place::SocketState::Missing,
            "premise: no socket and no lock file"
        );

        let mut second = jar_app(dir.path(), binary, crate::pane::jar::place::HOLD);
        second.restore_tasks(&saved);
        land(&mut second);
        finished(&mut second);
        let id = second.runtime.background_tasks.tasks[0].id;
        let output =
            String::from_utf8_lossy(&second.runtime.background_tasks.tasks[0].buffer).into_owned();
        // #2045: its program may still run, so a later restore looks again.
        assert_eq!(second.build_manifest().tasks, saved, "its saved session");
        assert_task_reads(&mut second, dir.path(), id, End::Unreached);
        assert_eq!(
            second.build_manifest().tasks,
            saved,
            "looking at it lost it"
        );
        assert!(
            output.contains("can't be found or reached") && !output.contains("has gone"),
            "the task's output doesn't say its jar can't be found or reached: {output:?}"
        );
        assert!(
            crate::pane::jar::runs(jar) && noted(dir.path()).is_some_and(alive),
            "premise: the jar and its program run on"
        );
    });
}

/// Background tasks with every kind of end, no jars: two running, one that
/// exited 0, one that exited 3, one with no exit to judge by. No pane is open.
fn with_every_end(test: impl FnOnce(&mut App, &Path)) {
    use crate::pane::pty_host::ProgramEnd;
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let dir = tmp.path().join("w");
        std::fs::create_dir(&dir).unwrap();
        let mut app = App::test_app(dir.clone());
        let ends = [
            None,
            Some(ProgramEnd::Code(0)),
            Some(ProgramEnd::Code(3)),
            Some(ProgramEnd::Unknown),
            None,
        ];
        for _ in &ends {
            app.start_capture("cat", "cat", "cat");
            app.background_capture();
        }
        let tasks = &mut app.runtime.background_tasks.tasks;
        assert_eq!(tasks.len(), ends.len(), "premise: a task per end");
        for (task, end) in tasks.iter_mut().zip(ends) {
            if let Some(end) = end {
                task.status = TaskStatus::Exited(end);
            }
        }
        test(&mut app, &dir);
    });
}

/// However narrow the terminal, the status bar shows the tasks' `bg:` tag
/// whole or not at all, in colour and in mono: never the running and
/// succeeded counts with the unknown one cut away. The `A` overlay's tag,
/// with a pane open, the same.
#[test]
fn a_narrow_status_bar_shows_the_tasks_tag_whole_or_not_at_all() {
    with_every_end(|app, dir| {
        let whole = "bg:2\u{25cf}1\u{2713}1\u{2717}1?";
        let mut cut = Vec::new();
        for mono in [false, true] {
            if app.view.theme.mono != mono {
                app.view.theme = app.view.theme.toggled();
            }
            for w in 10..=80 {
                if let Some(tag) = bg_in(&screen_of(app, w, 30), |_| true)
                    && tag != whole
                {
                    cut.push(format!("the status bar, mono={mono}, {w} wide: {tag:?}"));
                }
            }
        }
        // The overlay is drawn only where its whole block fits, wider than
        // the status bar needs.
        open_pane(app, dir);
        app.view.show_activity = true;
        for w in 10..=160 {
            if let Some(tag) = bg_in(&screen_of(app, w, 30), |_| true)
                && tag != whole
            {
                cut.push(format!("the A overlay, {w} wide: {tag:?}"));
            }
        }
        assert!(cut.is_empty(), "a bg: tag cut short of {whole:?}: {cut:#?}");
    });
}

/// A task a session saved, as spyc saves it, whose jar was then killed while
/// no spyc held it, as a crash of spyc and then of its jar leave it: its
/// socket and a free lock file left, their times `secs` in the past. The
/// spyc that saved it, and the jar's socket.
fn a_saved_task_whose_jar_was_killed(dir: &Path, secs: u64) -> (App, PathBuf) {
    use crate::pane::jar::place::{SocketState, socket_state};
    let mut first = jar_app(dir, built_jar(), crate::pane::jar::place::HOLD);
    let socket = start(&mut first, dir, End::Lost);
    crate::state::sessions::save_session(&first.build_manifest()).unwrap();
    // As a crash of spyc leaves it: the jar and its program run on.
    let capture = first.runtime.pending_capture.take().unwrap();
    capture.host.sever_jar();
    std::mem::forget(capture);
    let process = crate::pane::jar::process_of(u32::try_from(jar_pid(&socket)).unwrap())
        .expect("the jar runs");
    kill_jar(&socket);
    eventually("the jar is gone, its lock free", || {
        !crate::pane::jar::runs(process) && socket_state(&socket) == SocketState::Stale
    });
    backdate(&socket, secs);
    (first, socket)
}

/// Restore the tasks of the session saved in the test's state root, read
/// from the disk as `spyc -r` reads it, in a spyc started afresh, once
/// `before` has run on that spyc's jar place; then wait for the first task
/// to finish. That spyc, and the task's output.
fn restore_saved_tasks(
    dir: &Path,
    binary: PathBuf,
    before: impl FnOnce(&crate::pane::jar::Place),
) -> (App, String) {
    let saved = crate::state::sessions::load_manifests();
    assert_eq!(saved.len(), 1, "premise: the one session saved");
    let mut second = jar_app(dir, binary, crate::pane::jar::place::HOLD);
    before(second.runtime.jar_place.as_ref().expect("a jar place"));
    second.restore_tasks(&saved[0].tasks);
    land(&mut second);
    finished(&mut second);
    let output =
        String::from_utf8_lossy(&second.runtime.background_tasks.tasks[0].buffer).into_owned();
    (second, output)
}

/// A task a session restores, whose jar was killed while no spyc held it,
/// says its jar was lost though the restoring spyc's first jar start swept
/// the jar place ten seconds or more after the kill. Its output names the
/// task, never a tab.
#[test]
fn a_restored_task_whose_killed_jar_a_first_start_swept_says_jar_lost() {
    let dir = short_dir();
    let _program = EndIfOutlived(dir.path());
    crate::state::with_state_root(dir.path(), || {
        let (_first, _) = a_saved_task_whose_jar_was_killed(dir.path(), 60);
        let (mut second, output) = restore_saved_tasks(dir.path(), built_jar(), |place| {
            let n = crate::pane::jar::sweep_as_a_first_start_does(place);
            println!("the restoring spyc's sweep took {n} socket(s)");
        });
        let id = second.runtime.background_tasks.tasks[0].id;
        assert_task_reads(&mut second, dir.path(), id, End::Lost);
        assert!(
            output.contains("this task's jar has gone") && !output.contains("tab"),
            "the task's output doesn't name the task: {output:?}"
        );
    });
}

/// The same task, once another spyc, a process of its own, swept the jar
/// place ten seconds or more after the kill (its first jar start), says its
/// jar was lost all the same: what shows that the jar ended is on the disk
/// for any spyc to read, never in the memory of the spyc that swept, which
/// an `:upgrade`'s `exec` would lose as well.
#[test]
fn a_restored_task_whose_killed_jar_another_spyc_swept_says_jar_lost() {
    let dir = short_dir();
    let _program = EndIfOutlived(dir.path());
    crate::state::with_state_root(dir.path(), || {
        let (_first, _) = a_saved_task_whose_jar_was_killed(dir.path(), 60);
        let (mut second, output) = restore_saved_tasks(dir.path(), built_jar(), |_| {
            let n = another_spyc_sweeps(dir.path());
            println!("the other spyc's sweep took {n} socket(s)");
        });
        let id = second.runtime.background_tasks.tasks[0].id;
        assert_task_reads(&mut second, dir.path(), id, End::Lost);
        assert!(
            output.contains("this task's jar has gone"),
            "the task's output doesn't say its jar has gone: {output:?}"
        );
    });
}

/// Another spyc, a process of its own with the same state directory, whose
/// first jar start sweeps the jar place in `dir` ([`sweep_as_another_spyc`]).
/// How many sockets it took.
fn another_spyc_sweeps(dir: &Path) -> usize {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "app::harness_tests::jar_ends::sweep_as_another_spyc",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("JAR_TEST_SWEEP", dir)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .fork_output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    said.split("JAR_TEST_SWEPT=")
        .nth(1)
        .and_then(|n| n.split(|c: char| !c.is_ascii_digit()).next())
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("the other spyc never swept: {said:?}"))
}

/// Run by the tests here as another spyc, in a process of its own: the sweep
/// its first jar start runs, on the jar place [`jar_app`] makes in
/// `$JAR_TEST_SWEEP`, with that directory as its state root.
#[test]
#[ignore = "run by the tests here as another spyc, in a process of its own"]
fn sweep_as_another_spyc() {
    let Some(dir) = std::env::var_os("JAR_TEST_SWEEP").map(PathBuf::from) else {
        return;
    };
    crate::state::with_state_root(&dir, || {
        let app = jar_app(&dir, built_jar(), crate::pane::jar::place::HOLD);
        let place = app.runtime.jar_place.as_ref().expect("a jar place");
        let n = crate::pane::jar::sweep_as_a_first_start_does(place);
        println!("JAR_TEST_SWEPT={n}");
    });
}

/// A task a session restores, whose jar runs on: the restoring spyc's first
/// jar start sweeps while the jar's socket is old and its lock held, then a
/// logout's cleanup empties the socket directory (R4-1). A sweep keeps
/// nothing of a live jar, so nothing shows that the jar ended: `jar
/// unreachable`, never `jar lost`.
#[test]
fn a_restored_task_whose_live_jar_a_sweep_passed_over_never_says_jar_lost() {
    use crate::pane::jar::place::{SocketState, socket_state};
    use std::os::unix::fs::PermissionsExt;
    let dir = short_dir();
    let _program = EndIfOutlived(dir.path());
    crate::state::with_state_root(dir.path(), || {
        let binary = End::Unreached.jar(dir.path());
        let mut first = jar_app(dir.path(), binary.clone(), crate::pane::jar::place::HOLD);
        let socket = start(&mut first, dir.path(), End::Unreached);
        crate::state::sessions::save_session(&first.build_manifest()).unwrap();
        // As a crash of spyc leaves it: the jar and its program run on.
        let capture = first.runtime.pending_capture.take().unwrap();
        capture.host.sever_jar();
        std::mem::forget(capture);
        let jar = crate::pane::jar::process_of(u32::try_from(jar_pid(&socket)).unwrap())
            .expect("the jar runs");
        let _both = EndJarAndProgram {
            jar,
            dir: dir.path(),
        };
        backdate(&socket, 60);
        let (mut second, output) = restore_saved_tasks(dir.path(), binary, |place| {
            crate::pane::jar::sweep_as_a_first_start_does(place);
            assert_eq!(
                socket_state(&socket),
                SocketState::Live,
                "premise: the sweep passed over the live jar"
            );
            let sockets = socket.parent().expect("the socket's directory");
            std::fs::remove_dir_all(sockets).unwrap();
            std::fs::create_dir(sockets).unwrap();
            std::fs::set_permissions(sockets, std::fs::Permissions::from_mode(0o700)).unwrap();
            assert_eq!(
                socket_state(&socket),
                SocketState::Missing,
                "premise: no socket and no lock file"
            );
        });
        let id = second.runtime.background_tasks.tasks[0].id;
        assert_task_reads(&mut second, dir.path(), id, End::Unreached);
        assert!(
            output.contains("can't be found or reached") && !output.contains("has gone"),
            "the task's output doesn't say its jar can't be found or reached: {output:?}"
        );
        assert!(
            crate::pane::jar::runs(jar) && noted(dir.path()).is_some_and(alive),
            "premise: the jar and its program run on"
        );
    });
}

/// A foreground capture whose jar runs on where its take-back can't find or
/// reach it (its socket and lock file gone, R4-1), its lease lapsed: the
/// take-back's text names the capture, never a task or a tab.
#[test]
fn a_lapsed_capture_whose_jar_cant_be_found_names_the_capture() {
    let dir = short_dir();
    let _program = EndIfOutlived(dir.path());
    crate::state::with_state_root(dir.path(), || {
        let binary = End::Unreached.jar(dir.path());
        let mut app = jar_app(dir.path(), binary, crate::pane::jar::place::HOLD);
        let socket = start(&mut app, dir.path(), End::Unreached);
        let jar = crate::pane::jar::process_of(u32::try_from(jar_pid(&socket)).unwrap())
            .expect("the jar runs");
        let _both = EndJarAndProgram {
            jar,
            dir: dir.path(),
        };
        app.runtime
            .pending_capture
            .as_ref()
            .unwrap()
            .host
            .sever_jar();
        eventually("the capture's lease lapsed", || {
            app.runtime
                .pending_capture
                .as_mut()
                .is_some_and(|c| c.host.lapsed_lease().is_some())
        });
        std::fs::remove_file(&socket).unwrap();
        std::fs::remove_file(spyc_jar::lock::path(&socket)).unwrap();
        eventually("the capture's take-back started", || {
            app.drain_pending_capture();
            app.runtime
                .pending_capture
                .as_ref()
                .is_some_and(|c| c.jar_start.is_some())
        });
        land(&mut app);
        let mut text = String::new();
        eventually("the capture says why", || {
            app.drain_pending_capture();
            text = match app.runtime.pending_capture.as_ref() {
                Some(c) => String::from_utf8_lossy(&c.buffer).into_owned(),
                None => pager_text(&app),
            };
            text.contains("spyc:")
        });
        let said = &text[text.find("spyc:").unwrap()..];
        assert!(
            said.contains("this capture's jar")
                && !said.contains("this task's")
                && !said.contains("this tab's"),
            "a capture's take-back text doesn't name the capture: {said:?}"
        );
    });
}

/// Every line of the open pager, joined.
fn pager_text(app: &App) -> String {
    app.view.project().pager.as_ref().map_or_default(|view| {
        view.lines
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    })
}

/// Set the times of the socket at `socket` `secs` into the past, as a jar
/// that died that long ago leaves them: a running jar freshens them.
fn backdate(socket: &Path, secs: u64) {
    use rustix::fs::{AtFlags, CWD, Timespec, Timestamps};
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let then = Timespec {
        tv_sec: i64::try_from(now - secs).unwrap(),
        tv_nsec: 0,
    };
    let times = Timestamps {
        last_access: then,
        last_modification: then,
    };
    rustix::fs::utimensat(CWD, socket, &times, AtFlags::SYMLINK_NOFOLLOW).unwrap();
}

/// Every `bg:` tag in `rows`, each as far as its counts and glyphs go.
fn bg_all(rows: &[String]) -> Vec<String> {
    let glyphs = ['\u{25cf}', '\u{2713}', '\u{2717}', '?'];
    rows.iter()
        .flat_map(|row| {
            row.match_indices("bg:").map(move |(at, _)| {
                let tail: String = row[at + 3..]
                    .chars()
                    .take_while(|c| c.is_ascii_digit() || glyphs.contains(c))
                    .collect();
                format!("bg:{tail}")
            })
        })
        .collect()
}

/// At every width from 10 to 200, in colour and in mono, with no pane open
/// and with one, the `A` overlay off and on, every `bg:` tag on the screen
/// is whole: the overlay drawn over the status bar never leaves the running
/// and succeeded counts showing with the unknown one cut away.
#[test]
fn every_bg_tag_on_the_screen_is_whole_or_not_there() {
    with_every_end(|app, dir| {
        let whole = "bg:2\u{25cf}1\u{2713}1\u{2717}1?";
        let mut cut = Vec::new();
        let mut whole_seen = 0;
        for pane in [false, true] {
            if pane {
                open_pane(app, dir);
            }
            for overlay in [false, true] {
                app.view.show_activity = overlay;
                for mono in [false, true] {
                    if app.view.theme.mono != mono {
                        app.view.theme = app.view.theme.toggled();
                    }
                    for w in 10..=200 {
                        for tag in bg_all(&screen_of(app, w, 30)) {
                            if tag == whole {
                                whole_seen += 1;
                            } else {
                                cut.push(format!(
                                    "pane={pane} A={overlay} mono={mono}, {w} wide: {tag:?}"
                                ));
                            }
                        }
                    }
                }
            }
        }
        assert!(whole_seen > 0, "premise: the whole tag is drawn somewhere");
        assert!(cut.is_empty(), "a bg: tag cut short of {whole:?}: {cut:#?}");
    });
}

/// A live tab whose jar ended its lease, then went as a jar that ends does,
/// its socket and lock file first, then its process, taken back: `test` gets
/// the app, the tab's label and what its screen says once it has ended. The
/// record names the jar's process, which runs no more: that is the fact.
fn with_a_lapsed_tab_whose_jar_went(test: impl FnOnce(&mut App, &str, &str)) {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        live_tab(&mut app, dir.path());
        let socket = tabs(&mut app)
            .active()
            .jar_socket()
            .expect("the tab runs in a jar")
            .to_path_buf();
        let jar = tabs(&mut app)
            .active()
            .host
            .jar_facts()
            .process
            .expect("premise: the tab names its jar's process");
        let _both = EndJarAndProgram {
            jar,
            dir: dir.path(),
        };
        let pid = jar_pid(&socket);
        tabs(&mut app).active().host.sever_jar();
        eventually("the tab's lease lapsed", || {
            app.drain_pane_output();
            tabs(&mut app).active().lease_lapsed()
        });
        std::fs::remove_file(&socket).unwrap();
        std::fs::remove_file(spyc_jar::lock::path(&socket)).unwrap();
        rustix::process::kill_process(
            rustix::process::Pid::from_raw(pid).unwrap(),
            rustix::process::Signal::KILL,
        )
        .unwrap();
        eventually("the jar is gone", || !crate::pane::jar::runs(jar));
        assert!(app.retake_lapsed_tabs(), "premise: the tab is taken back");
        super::jar_start::land(&mut app);
        eventually("the tab ended, saying why", || {
            app.drain_pane_output();
            tabs(&mut app).mark_exited();
            tabs(&mut app).active().exit_status().is_some() && tab_text(&mut app).contains("spyc:")
        });
        let label = tabs(&mut app)
            .active_info()
            .label
            .as_given(crate::pane::tabs::AsGiven::ForTest)
            .to_string();
        let text = tab_text(&mut app);
        test(&mut app, &label, &text);
    });
}

/// What the active tab has shown, its scrollback and its screen, its
/// whitespace taken out, so a line the pane wrapped or scrolled away still
/// reads whole.
fn tab_text(app: &mut App) -> String {
    let lines = tabs(app)
        .active()
        .with_screen_mut(crate::ui::scrollback::lines_from_scrollback);
    lines
        .iter()
        .flat_map(|line| line.spans.iter())
        .flat_map(|span| span.content.chars())
        .filter(|c| !c.is_whitespace())
        .collect()
}

/// A lapsed tab whose jar, named by its process, went with its socket and
/// lock file says its jar has gone, never that its program may still run:
/// the process its record names doesn't run, which is the fact.
#[test]
fn a_lapsed_tab_whose_named_jar_went_with_its_files_says_its_jar_has_gone() {
    with_a_lapsed_tab_whose_jar_went(|_, label, text| {
        assert!(
            label.ends_with("[jar lost]"),
            "premise: the tab reads jar lost: {label:?}"
        );
        assert!(
            text.contains("hasgone") && !text.contains("maystillrun"),
            "a tab whose named jar is gone doesn't say so: {text:?}"
        );
    });
}

/// That tab names no program once its take-back failed, so `^a R` refuses
/// it and starts nothing; its screen says it can't be restarted, never that
/// `^a R` starts it again.
#[test]
fn a_tab_whose_take_back_found_its_jar_gone_promises_no_restart() {
    with_a_lapsed_tab_whose_jar_went(|app, _, text| {
        app.restart_active_tab();
        let flash = app.flash_text().unwrap_or_default().to_string();
        assert!(
            flash.contains("nothing was started") && !tabs(app).active().starting(),
            "premise: ^a R refuses the tab: {flash:?}"
        );
        assert!(
            !text.contains("^aRstartsitagain") && text.contains("can'tberestarted"),
            "the tab's screen promises a restart ^a R refuses ({flash:?}): {text:?}"
        );
    });
}

/// Take away the socket and lock file of the jar at `socket`, as someone
/// who empties its directory does; the jar, `End::Unreached`'s, doesn't put
/// them back within a test.
fn files_go(socket: &Path) {
    std::fs::remove_file(socket).unwrap();
    std::fs::remove_file(spyc_jar::lock::path(socket)).unwrap();
}

/// #2060: a tab's lease that ends after its jar's socket and lock file went,
/// the jar running on, is a lapse: the tab never reads `[jar lost]`, and its
/// take-back finds the jar that runs and says it can't be reached.
#[test]
fn a_lease_that_lapses_after_its_socket_and_lock_file_went_is_a_lapse() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let binary = End::Unreached.jar(dir.path());
        let mut app = jar_app(dir.path(), binary, crate::pane::jar::place::HOLD);
        live_tab(&mut app, dir.path());
        let socket = tabs(&mut app).active().jar_socket().unwrap().to_path_buf();
        let jar = crate::pane::jar::process_of(u32::try_from(jar_pid(&socket)).unwrap())
            .expect("the jar runs");
        let _both = EndJarAndProgram {
            jar,
            dir: dir.path(),
        };
        files_go(&socket);
        tabs(&mut app).active().host.sever_jar();
        eventually("the tab's connection ended", || {
            app.drain_pane_output();
            tabs(&mut app).mark_exited();
            tabs(&mut app).active().exit_status().is_some()
        });
        let read = tabs(&mut app)
            .active()
            .exit_status()
            .and_then(|s| s.signal().map(str::to_string));
        assert!(crate::pane::jar::runs(jar), "premise: the jar runs on");
        assert!(
            tabs(&mut app).active().lease_lapsed(),
            "a lease that ended while its jar runs reads {read:?}"
        );
        assert!(app.retake_lapsed_tabs(), "the tab is taken back");
        super::jar_start::land(&mut app);
        eventually("the tab says its jar can't be reached", || {
            app.drain_pane_output();
            tab_text(&mut app).contains("can'tbereached")
        });
        assert!(tabs(&mut app).active().detached());
    });
}

/// #2060 for a capture: a lease that ends after its jar's files went, the
/// jar running on, is one it takes its jar back from, not a lost jar.
#[test]
fn a_captures_lease_that_lapses_after_its_jars_files_went_is_a_lapse() {
    let dir = short_dir();
    let _program = EndIfOutlived(dir.path());
    crate::state::with_state_root(dir.path(), || {
        let binary = End::Unreached.jar(dir.path());
        let mut app = jar_app(dir.path(), binary, crate::pane::jar::place::HOLD);
        let socket = start(&mut app, dir.path(), End::Unreached);
        let jar = crate::pane::jar::process_of(u32::try_from(jar_pid(&socket)).unwrap())
            .expect("the jar runs");
        let _both = EndJarAndProgram {
            jar,
            dir: dir.path(),
        };
        files_go(&socket);
        let host = &mut app.runtime.pending_capture.as_mut().unwrap().host;
        host.sever_jar();
        let mut read = None;
        eventually("the capture's connection ended", || {
            read = host.child.try_wait().unwrap();
            read.is_some()
        });
        assert!(crate::pane::jar::runs(jar), "premise: the jar runs on");
        assert!(
            host.lapsed_lease().is_some(),
            "a lease that ended while its jar runs reads {read:?}"
        );
    });
}

/// A jar that takes its socket and lock file with it, as one that panics
/// does, leaves its tab `[jar lost]` when its connection ends, though its
/// process goes a moment after that: never a lapse.
#[test]
fn a_jar_that_ends_with_its_files_gone_reads_jar_lost() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let binary = End::Unreached.jar(dir.path());
        let mut app = jar_app(dir.path(), binary, crate::pane::jar::place::HOLD);
        live_tab(&mut app, dir.path());
        let socket = tabs(&mut app).active().jar_socket().unwrap().to_path_buf();
        let pid = rustix::process::Pid::from_raw(jar_pid(&socket)).unwrap();
        files_go(&socket);
        rustix::process::kill_process(pid, rustix::process::Signal::KILL).unwrap();
        eventually("the tab's connection ended", || {
            app.drain_pane_output();
            tabs(&mut app).mark_exited();
            tabs(&mut app).active().exit_status().is_some()
        });
        assert_eq!(
            tabs(&mut app)
                .active()
                .exit_status()
                .and_then(portable_pty::ExitStatus::signal),
            Some("jar lost")
        );
    });
}

/// Write `go` to task 0's program, wait for its exit, 0, and end the test's
/// interest in it.
fn it_runs_on_here(app: &mut App) {
    assert!(
        matches!(
            app.runtime.background_tasks.tasks[0].status,
            TaskStatus::Running
        ),
        "the task wasn't taken back: {:?}",
        app.runtime.background_tasks.tasks[0].status
    );
    app.runtime.background_tasks.tasks[0]
        .host
        .write_all(b"go\r")
        .unwrap();
    finished(app);
    assert!(
        matches!(
            app.runtime.background_tasks.tasks[0].status,
            TaskStatus::Exited(crate::pane::pty_host::ProgramEnd::Code(0))
        ),
        "its program's end: {:?}",
        app.runtime.background_tasks.tasks[0].status
    );
    assert_eq!(app.build_manifest().tasks, [], "an ended task stays saved");
}

/// Let `app`'s capture go as a crash of spyc does: its jar and its program
/// run on.
fn crash_with_its_capture(app: &mut App) {
    let capture = app.runtime.pending_capture.take().unwrap();
    capture.host.sever_jar();
    std::mem::forget(capture);
}

/// A spyc whose jar place keeps no token, so it can't take back the jars
/// there: they run on without it.
fn without_tokens(dir: &Path) -> App {
    use std::os::unix::fs::PermissionsExt;
    let mut app = jar_app(dir, built_jar(), crate::pane::jar::place::HOLD);
    let tokens = dir.join("no-tokens");
    std::fs::create_dir(&tokens).unwrap();
    std::fs::set_permissions(&tokens, std::fs::Permissions::from_mode(0o700)).unwrap();
    app.runtime.jar_place.as_mut().unwrap().tokens = tokens;
    app
}

/// #1806: a restored task whose jar this spyc can't take back is `detached`,
/// says why, and stays in this spyc's session: a restore of it that can takes
/// the program back, the one that ran. This spyc doesn't say meanwhile that
/// it holds the jar.
#[test]
fn a_detached_task_stays_saved_and_is_taken_back_by_a_later_restore() {
    let dir = short_dir();
    let _program = EndIfOutlived(dir.path());
    crate::state::with_state_root(dir.path(), || {
        let mut first = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let socket = start(&mut first, dir.path(), End::Lost);
        let program = noted(dir.path());
        let saved = first.build_manifest().tasks;

        let mut second = without_tokens(dir.path());
        second.restore_tasks(&saved);
        land(&mut second);
        finished(&mut second);
        let id = second.runtime.background_tasks.tasks[0].id;
        let title = App::build_task_viewer_for(id, &second.runtime.background_tasks.tasks[0]).title;
        assert!(title.contains("detached"), "premise: {title:?}");
        assert_eq!(second.build_manifest().tasks, saved, "its saved session");
        assert!(
            title.contains("detached: its program still runs in its jar"),
            "its title doesn't say why: {title:?}"
        );
        let shown = String::from_utf8_lossy(&second.runtime.background_tasks.tasks[0].buffer);
        assert!(
            shown.contains(":task-drop") && !shown.contains("^a "),
            "its output says what a tab can do: {shown:?}"
        );
        assert_eq!(second.holds_jars(&[socket]), [false], "it says it holds it");

        crash_with_its_capture(&mut first);
        let mut third = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        third.restore_tasks(&second.build_manifest().tasks);
        land(&mut third);
        third.drain_background_tasks();
        assert_eq!(noted(dir.path()), program, "a second program was started");
        it_runs_on_here(&mut third);
    });
}

/// #1806: a capture whose jar let spyc go, its program running on, stays as a
/// background task once its pager shows its end, so the session names its jar.
#[test]
fn a_capture_let_go_stays_as_a_task_and_saved() {
    let dir = short_dir();
    let _program = EndIfOutlived(dir.path());
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let socket = start(&mut app, dir.path(), End::Lost);
        let saved = app.build_manifest().tasks;
        let size = (24, 80);
        let why = "This tab's jar refused this spyc.\n^a x closes this tab.";
        let stand_in = crate::pane::jar::detached(&socket, why, size);
        let host = &mut app.runtime.pending_capture.as_mut().unwrap().host;
        host.sever_jar();
        let let_go = std::mem::replace(
            host,
            crate::pane::pty_host::PtyHost::around_jar(stand_in, size).unwrap(),
        );
        std::mem::forget(let_go);
        eventually("the capture finished", || {
            app.drain_pending_capture();
            app.runtime.pending_capture.is_none()
        });
        let (title, _) = pager_title_and_last(&app);
        assert!(title.contains("detached"), "premise: {title:?}");
        assert_eq!(app.build_manifest().tasks, saved, "its saved session");
        assert!(
            title.contains("detached: its jar refused this spyc"),
            "its title doesn't say why: {title:?}"
        );
        app.apply_pager_action(crate::app::pager_handler::PagerAction::Close);
        assert_eq!(
            app.build_manifest().tasks,
            saved,
            "closing its pager lost it"
        );

        // A later restore takes it back, so the test ends its program there.
        let mut next = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        next.restore_tasks(&saved);
        land(&mut next);
        next.drain_background_tasks();
        it_runs_on_here(&mut next);
    });
}

/// #2045: a quit takes the tasks it ended out of the saved session, and
/// leaves there one whose program it couldn't reach.
#[test]
fn a_quit_leaves_a_detached_task_in_the_saved_session() {
    let dir = short_dir();
    let _program = EndIfOutlived(dir.path());
    crate::state::with_state_root(dir.path(), || {
        let mut first = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        start(&mut first, dir.path(), End::Lost);
        let saved = first.build_manifest().tasks;
        let mut second = without_tokens(dir.path());
        second.state.session_id = Some(4242);
        second.restore_tasks(&saved);
        land(&mut second);
        finished(&mut second);
        crate::state::sessions::save_session(&second.build_manifest()).unwrap();
        second.end_tasks_at_quit();
        let left = (crate::state::sessions::load_manifests().into_iter())
            .find(|m| m.id == 4242)
            .expect("the session is saved");
        assert_eq!(left.tasks, saved, "the quit forgot it");
        assert!(noted(dir.path()).is_some_and(alive), "the quit ended it");
        let host = &mut first.runtime.pending_capture.as_mut().unwrap().host;
        host.shutdown(std::time::Duration::from_millis(500));
    });
}

/// #1806: `C` in a detached task's viewer takes it back here, its output from
/// the start, once its jar can be taken; `:task-drop` takes one out of the
/// list and the saved session, its program running on.
#[test]
fn a_detached_task_is_taken_back_or_dropped_on_request() {
    use crate::app::pager_handler::{PagerAction, pager_menu};
    let dir = short_dir();
    let _program = EndIfOutlived(dir.path());
    crate::state::with_state_root(dir.path(), || {
        let mut first = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        start(&mut first, dir.path(), End::Lost);
        let saved = first.build_manifest().tasks;
        let program = noted(dir.path());
        crash_with_its_capture(&mut first);
        for take_back in [false, true] {
            let mut app = without_tokens(dir.path());
            app.restore_tasks(&saved);
            land(&mut app);
            finished(&mut app);
            std::fs::remove_dir(dir.path().join("no-tokens")).unwrap();
            app.runtime.jar_place.as_mut().unwrap().tokens = dir.path().join("tokens");
            let id = app.runtime.background_tasks.tasks[0].id;
            app.foreground_task(Some(id));
            let (facts, _) = app.pager_facts().expect("its viewer is open");
            let rows = pager_menu(facts);
            assert!(
                rows.contains(&PagerAction::Continue) && rows.contains(&PagerAction::Drop),
                "its menu: {rows:?}"
            );
            if take_back {
                app.apply_pager_action(PagerAction::Continue);
                land(&mut app);
                app.drain_background_tasks();
                assert_eq!(noted(dir.path()), program, "a second program was started");
                assert_eq!(app.build_manifest().tasks, saved, "taken back, not saved");
                it_runs_on_here(&mut app);
            } else {
                app.apply_pager_action(PagerAction::Drop);
                assert_eq!(app.build_manifest().tasks, [], "dropped, still saved");
                assert!(app.view.project().pager.is_none(), "its viewer stays open");
                assert!(program.is_some_and(alive), "dropping it ended its program");
            }
        }
    });
}

/// A quit while a task is being taken back, or once it has landed and before
/// its end is read, keeps it in the saved session when it turns out
/// `detached`: its program runs on, for a later restore to take back.
fn a_quit_keeps_a_task_let_go(landed: bool) {
    let dir = short_dir();
    let _program = EndIfOutlived(dir.path());
    crate::state::with_state_root(dir.path(), || {
        let mut first = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        start(&mut first, dir.path(), End::Lost);
        let saved = first.build_manifest().tasks;
        crash_with_its_capture(&mut first);
        let mut second = without_tokens(dir.path());
        second.state.session_id = Some(4242);
        second.restore_tasks(&saved);
        crate::state::sessions::save_session(&second.build_manifest()).unwrap();
        if landed {
            land(&mut second);
        }
        second.end_tasks_at_quit();
        let left = (crate::state::sessions::load_manifests().into_iter())
            .find(|m| m.id == 4242)
            .expect("the session is saved")
            .tasks;
        assert!(noted(dir.path()).is_some_and(alive), "the quit ended it");
        let mut next = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        next.restore_tasks(&saved);
        land(&mut next);
        next.drain_background_tasks();
        it_runs_on_here(&mut next);
        assert_eq!(left, saved, "the quit forgot a task whose program ran on");
    });
}

#[test]
fn a_quit_keeps_a_task_being_taken_back_that_was_let_go() {
    a_quit_keeps_a_task_let_go(false);
}

#[test]
fn a_quit_keeps_a_task_just_landed_that_was_let_go() {
    a_quit_keeps_a_task_let_go(true);
}

/// #2501: a quit that ends the only thing its session had to bring back, a
/// running task, leaves no session behind and doesn't say `spyc -r` restores
/// one, keeping what else its last line said. One with a split to bring back
/// stays, without the task.
#[test]
fn a_quit_that_ended_all_its_session_had_leaves_none() {
    for split in [false, true] {
        let dir = short_dir();
        let _program = EndIfOutlived(dir.path());
        crate::state::with_state_root(dir.path(), || {
            let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
            app.state.session_id = Some(4242);
            start(&mut app, dir.path(), End::Lost);
            app.state.active_project_mut().vsplit = split.then_some(state::VSplit {
                width_pct: 50,
                mode: state::VsplitMode::TopOnly,
                focus: state::Side::Left,
            });
            app.runtime.cwd_file = Some(dir.path().join("no-such-dir").join("cwd"));
            app.save_session();
            app.write_cwd_file();
            assert!(
                crate::state::sessions::session_exists(4242),
                "premise: saved before the teardown, for a crash part-way through it"
            );
            app.end_tasks_at_quit();
            let said = app.exit_summary.clone().unwrap_or_default();
            assert_eq!(
                (
                    crate::state::sessions::session_exists(4242),
                    said.contains("restore with spyc -r")
                ),
                (split, split),
                "with a split: {split}: {said}"
            );
            assert_eq!(said.contains("no session saved"), !split, "{said}");
            assert!(said.contains("cwd NOT written to"), "{said}");
        });
    }
}
