//! SPYC-TRAP `jar-signals-through-the-jar` for tasks and captures (#1400):
//! every signal spyc sends a task's or a `!` capture's program in a jar goes
//! as a frame to its jar, never to the pid the jar reported, which after the
//! program's exit may be anyone's. Each case gives a fake jar a bystander's
//! pid to report, does what the user does, and checks that the jar was asked
//! and the bystander left alone.

use crate::fork_lock::Fork;

use super::jar_start::short_dir;
use super::*;
use crate::app::ForegroundExec;
use crate::pane::jar::fake::{FakeJar, Heard, WAIT, host_in_fake_jar};
use crate::pane::pty_host::PtyHost;
use spyc_jar::proto::{JarSignal, Msg};
use std::io::{BufRead, Write};
use std::sync::mpsc;

/// What the test types after the action it checks: every frame before it is
/// that action's.
const MARK: &[u8] = b"spyc-test-mark";

/// A process of the test's own, in a process group of its own, standing for
/// whatever now holds the pid the jar reported. It echoes each line it is
/// given, so a stopped or ended one is seen by its not answering.
struct Bystander {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    lines: mpsc::Receiver<String>,
}

impl Bystander {
    fn new() -> Self {
        use std::os::unix::process::CommandExt;
        let mut child = std::process::Command::new("cat")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .process_group(0)
            .fork_spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            stdin,
            lines,
        }
    }

    fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Whether it still answers: `Err` says how it didn't.
    fn answers(&mut self) -> Result<(), String> {
        writeln!(self.stdin, "ping").map_err(|e| format!("it can't be written to: {e}"))?;
        match self.lines.recv_timeout(WAIT) {
            Ok(_) => Ok(()),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err("it ended".into()),
            Err(mpsc::RecvTimeoutError::Timeout) => Err("it stopped answering".into()),
        }
    }

    /// The bystander, still running, or the test fails saying what spyc did
    /// to it.
    fn untouched(&mut self) {
        if let Err(how) = self.answers() {
            panic!("the bystander holding the pid the jar reported was signalled: {how}");
        }
    }
}

impl Drop for Bystander {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn app_in(tmp: &crate::pane::jar::test_dir::TestDir) -> App {
    let dir = tmp.join("w");
    std::fs::create_dir_all(&dir).unwrap();
    App::test_app_in_jars(dir, tmp)
}

/// A live `!` capture whose program runs in a fake jar that reports `pid`.
fn jarred_capture(app: &mut App, pid: u32) -> FakeJar {
    app.start_landed_capture("cat", "cat", "cat");
    let capture = app
        .runtime
        .pending_capture
        .as_mut()
        .expect("premise: the capture runs");
    let (jar, host) = host_in_fake_jar(pid);
    capture.host = host;
    jar
}

/// A background task whose program runs in a fake jar that reports `pid`,
/// and its id.
fn jarred_task(app: &mut App, pid: u32) -> (FakeJar, u32) {
    let jar = jarred_capture(app, pid);
    app.background_capture();
    let id = app
        .runtime
        .background_tasks
        .tasks
        .last()
        .expect("premise: the capture became a task")
        .id;
    (jar, id)
}

fn task(app: &mut App, id: u32) -> &mut crate::app::tasks::BackgroundTask {
    app.runtime
        .background_tasks
        .tasks
        .iter_mut()
        .find(|t| t.id == id)
        .expect("the task")
}

fn capture_host(app: &mut App) -> &mut PtyHost {
    &mut app
        .runtime
        .pending_capture
        .as_mut()
        .expect("the capture")
        .host
}

/// Carry `fx` out as the loop does.
pub(super) fn run(app: &mut App, fx: Vec<Effect>) {
    use ratatui::backend::CrosstermBackend;
    use ratatui::layout::Rect;
    use ratatui::{Terminal, TerminalOptions, Viewport};
    let mut terminal = Terminal::with_options(
        CrosstermBackend::new(crate::term_out::TermOut::default()),
        TerminalOptions {
            viewport: Viewport::Fixed(Rect::new(0, 0, 100, 32)),
        },
    )
    .unwrap();
    let fg = ForegroundExec {
        park: std::sync::Arc::default(),
        acked: std::sync::Arc::default(),
        reader_done: std::sync::Arc::default(),
        reader: std::thread::current(),
    };
    app.run_effects(fx, &mut terminal, &fg);
}

/// Every frame the jar got before [`MARK`], pings aside.
fn before_mark(jar: &FakeJar) -> Vec<Msg> {
    let mut got = Vec::new();
    loop {
        match jar.next() {
            Msg::Input { bytes } if bytes == MARK => return got,
            m => got.push(m),
        }
    }
}

/// The signals among `frames`.
fn signals(frames: &[Msg]) -> Vec<JarSignal> {
    frames
        .iter()
        .filter_map(|m| match m {
            Msg::Signal { signal } => JarSignal::from_wire(*signal),
            _ => None,
        })
        .collect()
}

/// What the jar was told of its program being stopped, and its signals, in
/// order.
fn stops(frames: &[Msg]) -> Vec<String> {
    let said = |m: &Msg| match m {
        Msg::Signal { signal } => JarSignal::from_wire(*signal).map(|s| format!("{s:?}")),
        Msg::SetInfo { key, value } if key == "suspended" => Some(format!("suspended={value}")),
        _ => None,
    };
    frames.iter().filter_map(said).collect()
}

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

/// `:pause` on a task in a jar asks the jar to stop it, told first that the
/// program is stopped: a spyc killed between the two leaves a mark one
/// `:resume` takes off.
#[test]
fn pausing_a_jarred_task_asks_its_jar() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut other = Bystander::new();
        let mut app = app_in(&tmp);
        let (jar, id) = jarred_task(&mut app, other.pid());

        let fx = app.pause_task(Some(id));
        run(&mut app, fx);

        other.untouched();
        task(&mut app, id).host.write_all(MARK).unwrap();
        assert_eq!(stops(&before_mark(&jar)), ["suspended=yes", "Stop"]);
        assert!(task(&mut app, id).paused, "the task is paused");
    });
}

/// `:resume` on a paused task in a jar asks the jar to continue it, and tells
/// it so after.
#[test]
fn resuming_a_jarred_task_asks_its_jar() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut other = Bystander::new();
        let mut app = app_in(&tmp);
        let (jar, id) = jarred_task(&mut app, other.pid());
        task(&mut app, id).paused = true;

        let fx = app.resume_task(Some(id));
        run(&mut app, fx);

        task(&mut app, id).host.write_all(MARK).unwrap();
        assert_eq!(stops(&before_mark(&jar)), ["Continue", "suspended="]);
        assert!(!task(&mut app, id).paused, "the task runs again");
        other.untouched();
    });
}

/// `^C` in the task viewer interrupts a task in a jar through its jar.
#[test]
fn interrupting_a_jarred_task_asks_its_jar() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut other = Bystander::new();
        let mut app = app_in(&tmp);
        let (jar, id) = jarred_task(&mut app, other.pid());

        let said = app.interrupt_task(Some(id));

        other.untouched();
        assert!(said.is_ok(), "{said:?}");
        task(&mut app, id).host.write_all(MARK).unwrap();
        assert_eq!(signals(&before_mark(&jar)), [JarSignal::Interrupt]);
    });
}

/// A paused task in a jar moved to a tab is continued by its jar.
#[test]
fn a_paused_jarred_task_moved_to_a_tab_is_continued_by_its_jar() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut other = Bystander::new();
        let mut app = app_in(&tmp);
        let (jar, id) = jarred_task(&mut app, other.pid());
        task(&mut app, id).paused = true;

        app.promote_task_to_pane(Some(id));

        let tabs = app
            .runtime
            .project_mut()
            .pane_tabs
            .as_mut()
            .expect("the task became a tab");
        tabs.active_mut().send_bytes(MARK).unwrap();
        assert_eq!(signals(&before_mark(&jar)), [JarSignal::Continue]);
        other.untouched();
    });
}

/// `:fg` on a paused task in a jar continues it through its jar.
#[test]
fn a_paused_jarred_task_brought_to_the_foreground_is_continued_by_its_jar() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut other = Bystander::new();
        let mut app = app_in(&tmp);
        let (jar, id) = jarred_task(&mut app, other.pid());
        task(&mut app, id).paused = true;

        app.foreground_task(Some(id));

        capture_host(&mut app).write_all(MARK).unwrap();
        assert_eq!(signals(&before_mark(&jar)), [JarSignal::Continue]);
        other.untouched();
    });
}

/// `^C` in a live capture in a jar interrupts it through its jar.
#[test]
fn ctrl_c_in_a_jarred_capture_asks_its_jar() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut other = Bystander::new();
        let mut app = app_in(&tmp);
        let jar = jarred_capture(&mut app, other.pid());

        let fx = app.handle_key(ctrl('c')).unwrap();
        run(&mut app, fx);

        other.untouched();
        capture_host(&mut app).write_all(MARK).unwrap();
        assert_eq!(signals(&before_mark(&jar)), [JarSignal::Interrupt]);
        assert!(app.runtime.pending_capture.is_some(), "the capture runs on");
    });
}

/// Where the jar reports another job in its PTY's foreground (a capture's
/// shell runs its command as a job of its own), `^C` asks the jar alone,
/// which interrupts that job itself (`jar_captures`, with a real jar): no
/// byte is typed for it, and no number is signalled.
#[test]
fn ctrl_c_with_another_job_in_the_foreground_asks_the_jar_alone() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut program = Bystander::new();
        let mut job = Bystander::new();
        let mut app = app_in(&tmp);
        let mut jar = jarred_capture(&mut app, program.pid());
        jar.send(&Msg::Foreground { pgid: job.pid() });
        let mut patience = crate::patience::Patience::new(
            "the wait in ctrl_c_with_another_job_in_the_foreground_asks_the_jar_alone",
        );
        while capture_host(&mut app).foreground_pgrp() != Some(job.pid()) {
            patience.tick(|| "the jar's foreground never reached the host".to_string());
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        let fx = app.handle_key(ctrl('c')).unwrap();
        run(&mut app, fx);

        job.untouched();
        program.untouched();
        capture_host(&mut app).write_all(MARK).unwrap();
        let frames = before_mark(&jar);
        assert_eq!(signals(&frames), [JarSignal::Interrupt], "{frames:?}");
        assert!(
            !frames.contains(&Msg::Input { bytes: vec![0x03] }),
            "a byte typed for ^C, which a raw-mode reader takes as data: {frames:?}"
        );
    });
}

/// `^\` in a live capture in a jar kills it through its jar, the job
/// in its foreground included: neither number the jar reported is
/// signalled.
#[test]
fn ctrl_backslash_in_a_jarred_capture_kills_through_its_jar() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let mut program = Bystander::new();
        let mut job = Bystander::new();
        let mut app = app_in(&tmp);
        let mut jar = jarred_capture(&mut app, program.pid());
        jar.send(&Msg::Foreground { pgid: job.pid() });
        let mut patience = crate::patience::Patience::new(
            "the wait in ctrl_backslash_in_a_jarred_capture_kills_through_its_jar",
        );
        while capture_host(&mut app).foreground_pgrp() != Some(job.pid()) {
            patience.tick(|| "the jar's foreground never reached the host".to_string());
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        let fx = app.handle_key(ctrl('\\')).unwrap();
        run(&mut app, fx);

        job.untouched();
        program.untouched();
        assert!(app.runtime.pending_capture.is_none(), "the capture is gone");
        loop {
            if let Msg::Signal { signal } = jar.next() {
                assert_eq!(JarSignal::from_wire(signal), Some(JarSignal::Kill));
                break;
            }
        }
    });
}

/// #2467: `^\` on a capture that printed more than spyc has read. Its exit
/// comes behind that output, and its jar stays until spyc says it has the exit:
/// what nobody will read is dropped, so spyc gets there.
#[test]
fn a_killed_captures_exit_is_taken_past_output_nobody_read() {
    let tmp = short_dir();
    crate::state::with_state_root(tmp.path(), || {
        let program = Bystander::new();
        let mut app = app_in(&tmp);
        let mut jar = jarred_capture(&mut app, program.pid());
        // More than the reader's two channels hold (512 and 64), so it can't
        // reach the exit; the rest fits in macOS's socket.
        for offset in 0..620 {
            jar.send(&Msg::Output {
                offset,
                bytes: b"x".to_vec(),
            });
        }
        let fx = app.handle_key(ctrl('\\')).unwrap();
        run(&mut app, fx);
        loop {
            match jar.heard_for("spyc's word that it has the exit") {
                Heard::Frame(Msg::AckExit) => break,
                Heard::Frame(_) => {}
                Heard::Closed => panic!("spyc left with the program's exit unread"),
            }
        }
    });
}

/// A host whose jar has gone signals nothing at all, once the jar can't be
/// asked: the pid it reported may be anyone's now, so a send the jar fails
/// has no fallback to the pid.
#[test]
fn a_host_whose_jar_has_gone_signals_no_number() {
    let mut other = Bystander::new();
    let (jar, host) = host_in_fake_jar(other.pid());
    jar.vanish();
    let mut patience =
        crate::patience::Patience::new("the wait in a_host_whose_jar_has_gone_signals_no_number");
    while host.signal(JarSignal::Stop).is_ok() {
        patience.tick(|| "the jar's going was never seen".to_string());
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let _ = host.signal_foreground(JarSignal::Kill);
    let _ = host.signal(JarSignal::Interrupt);
    other.untouched();
}

/// Who in spyc may signal a process by its number. A jarred program's pid is
/// its jar's report, so only the jar may signal it; spyc signals by number
/// only what it started and reaps itself, and only where it is listed here
/// with why. Fails closed: each listed file must still hold a site, and the
/// scan must have read spyc's sources.
#[test]
fn no_number_is_signalled_outside_the_listed_sites() {
    /// The lines that may signal by number, each by its file, once, and why.
    /// A program on spyc's own PTY is its child; a jarred host's branch
    /// returns before these (`pane::jar::tests::every_signal_goes_through_the_jar`,
    /// and `a_host_whose_jar_has_gone_signals_no_number` above).
    const OWN_CHILD: &str = "a program on spyc's own PTY, its child, after the jarred branch";
    const ALLOWED: &[(&str, &str, &str)] = &[
        (
            "src/pane/pty_host.rs",
            "kill_group(group, local_signal(signal));",
            OWN_CHILD,
        ),
        (
            "src/pane/pty_host.rs",
            "_ => kill_group_checked(pid, local_signal(signal)),",
            OWN_CHILD,
        ),
        (
            "src/pane/pty_host.rs",
            "kill_group_checked(pgrp, local_signal(signal))",
            OWN_CHILD,
        ),
        (
            "src/pane/pty_host.rs",
            "let send = |group| kill_group_checked(group, local_signal(signal));",
            OWN_CHILD,
        ),
        (
            "src/pane/pty_host.rs",
            "fn kill_group(pid: u32, sig: rustix::process::Signal) {",
            "the helper itself",
        ),
        (
            "src/pane/pty_host.rs",
            "let _ = rustix::process::kill_process_group(rpid, sig);",
            "the helper itself",
        ),
        (
            "src/pane/pty_host.rs",
            "fn kill_group_checked(pid: u32, sig: rustix::process::Signal) -> anyhow::Result<()> {",
            "the helper itself",
        ),
        (
            "src/pane/pty_host.rs",
            "rustix::process::kill_process_group(rpid, sig)",
            "the helper itself",
        ),
        (
            "src/pane/pty_host/reap.rs",
            "let signal = move |sig| kill_group(pid, sig);",
            "a program on spyc's own PTY, its child, that outlived its terminal and was just found \
             running (`outlived_its_terminal`, which leaves a jarred one to its jar)",
        ),
        (
            "src/app/proc.rs",
            "let _ = rustix::process::kill_process_group(pid, Signal::CONT);",
            "a foreground child spyc started on its own terminal, stopped and not yet reaped, so its \
             group is still its own",
        ),
        (
            "src/pane/jar/attach/takeover.rs",
            "rustix::process::kill_process(target, signal)",
            "`spyc attach` ends the attach client the session's jar names, never a jar's program",
        ),
        (
            "src/remote/given_up.rs",
            "rustix::process::kill_process_group(group, rustix::process::Signal::KILL)",
            "an `ssh` spyc waits for and what it started: the group its child, not yet reaped, \
             leads (`remote::own_session::apart`)",
        ),
        (
            "src/remote/own_session.rs",
            "let _ = rustix::process::kill_process_group(self.group, signal);",
            "spyc's own ssh master for a remote host and what it started: the group its child, \
             not yet reaped, leads (`remote::own_session::Leader::end`)",
        ),
        (
            "src/remote/own_session.rs",
            "let _ = rustix::process::kill_process_group(group, Signal::TERM);",
            "the same groups, as a signal ends spyc: a master whose number is there isn't reaped",
        ),
        // A clipboard helper is spyc's child, and only the thread of its copy reaps
        // it. That thread signals nothing after (`clipboard::helper::run`).
        (
            "src/clipboard/helper/programs.rs",
            "let _ = kill_process_group(self.helper, Signal::STOP);",
            "the group the system's helper leads: it isn't reaped, so the number is its own",
        ),
        (
            "src/clipboard/helper/programs.rs",
            "let _ = kill_process(program, Signal::STOP);",
            "the user's command, not reaped, or a program found just now by its parent, \
             which was stopped first: it can't reap it, so the pid is still that child's",
        ),
        (
            "src/clipboard/helper/programs.rs",
            "let _ = kill_process_group(self.helper, signal);",
            "the group the system's helper leads: it isn't reaped, so the number is its own",
        ),
        (
            "src/clipboard/helper/programs.rs",
            "let _ = kill_process(*program, signal);",
            "the same programs, a parent last, so none is reaped before its turn. `end` finds \
             them again just before. `go_on` doesn't: had something else continued them \
             meanwhile, a pid could be another's, and SIGCONT ends nothing",
        ),
        (
            "src/clipboard/helper/unsent.rs",
            "let _ = kill_process_group(pid, Signal::KILL);",
            "the system's helper as a signal ends spyc: `is_over` takes its number away \
             before it is reaped",
        ),
        (
            "src/clipboard/helper/unsent.rs",
            "let _ = kill_process(pid, Signal::KILL);",
            "the user's command, the same way",
        ),
        (
            "src/handover_fault.rs",
            "let _ = kill_process(getpid(), Signal::KILL);",
            "a debug build's handover fault: spyc ends itself, as a crash would",
        ),
        (
            "src/terminal/looks.rs",
            "let _ = kill_process(getpid(), Signal::WINCH);",
            "spyc has its own input reader look: a window's change, which ends nothing",
        ),
        (
            "src/test_jars.rs",
            "kill_process_group(own, Signal::KILL),",
            "a test ending its own jar's group, its program's before the program's `setsid`",
        ),
        (
            "src/test_jars.rs",
            "kill_process_group(group, Signal::CONT),",
            "a test ending the groups its own jar's children lead",
        ),
        (
            "src/test_jars.rs",
            "kill_process_group(group, Signal::KILL),",
            "a test ending the groups its own jar's children lead",
        ),
        (
            "src/test_jars.rs",
            "ended_or_gone(kill_process(pid, signal), \"the program\", pid);",
            "a test ending its own jar's program, by its pid",
        ),
        (
            "src/test_jars.rs",
            "ended_or_gone(kill_process_group(pid, signal), \"the program's group\", pid);",
            "a test ending its own jar's program, by the group it leads",
        ),
    ];
    const CALLS: &[&str] = &[
        "kill_process_group(",
        "kill_process(",
        "kill_pg(",
        "kill_group(",
        "kill_group_checked(",
        "killpg(",
        "libc::kill(",
    ];
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let files: Vec<String> = crate::guard_support::repo_files(root, &["rs"])
        .into_iter()
        .filter(|p| p.starts_with("src/"))
        .filter(|p| {
            let name = p.rsplit('/').next().unwrap_or("");
            name != "tests.rs"
                && name != "test_support.rs"
                && name != "test_dir.rs"
                && !name.ends_with("_tests.rs")
                && !p.contains("_tests/")
                && !p.contains("/tests/")
        })
        .collect();
    assert!(
        files.len() > 200,
        "only {} source files read: the guard reads the wrong place",
        files.len()
    );
    let mut offenders = Vec::new();
    let mut seen = vec![0usize; ALLOWED.len()];
    for path in &files {
        let src = std::fs::read_to_string(root.join(path)).unwrap();
        let production = crate::guard_support::production_half(&src);
        for (n, line) in production.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            let calls = CALLS.iter().any(|call| {
                code.match_indices(call).any(|(at, _)| {
                    !code[..at]
                        .chars()
                        .next_back()
                        .is_some_and(|c| c.is_alphanumeric() || c == '_')
                })
            });
            if !calls {
                continue;
            }
            match ALLOWED
                .iter()
                .position(|(file, allowed, _)| file == path && line.trim() == *allowed)
            {
                Some(i) if seen[i] == 0 => seen[i] = 1,
                _ => offenders.push(format!("{path}:{}: {}", n + 1, line.trim())),
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "a process signalled by its number: a jarred program's goes to its jar \
         (`PtyHost`), and anything else is listed here with why:\n{}",
        offenders.join("\n")
    );
    let stale: Vec<_> = ALLOWED
        .iter()
        .zip(&seen)
        .filter(|(_, seen)| **seen == 0)
        .map(|((file, line, _), _)| format!("{file}: {line}"))
        .collect();
    assert!(stale.is_empty(), "listed lines that are gone: {stale:?}");
}
