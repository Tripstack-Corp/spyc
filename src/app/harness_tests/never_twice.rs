//! A program never runs twice (#1344). Every start whose record names a jar
//! asks that jar first; a tab this spyc owned is taken back for as long as
//! its jar runs, however long the jar is silent and whatever connection of
//! this spyc's still holds it; `^a R` on a tab whose jar runs ends the
//! program there before anything starts, or refuses when another spyc owns
//! it; and a detached tab says why on its screen.

use crate::fork_lock::Fork;

use super::jar_start::{built_jar, eventually, jar_app, jar_says, land, short_dir, tabs};
use super::*;
use std::io::{BufRead, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

mod checker;
mod checker_model;
mod earlier;
mod ended_away;
mod ended_elsewhere;
mod exited;
mod failed_first;
mod files_gone;
mod had_ended;
mod landed;
mod leaves_running;
mod left_to_end;
mod let_go;
mod looks_first;
mod no_thread_left;
mod nothing_left;
mod old_save;
mod random_orders;
mod refused_token;
mod refuted;
mod reopened;
mod replaced;
mod said;
mod saved;
mod start_held;
mod starting;
mod starts_again;
mod survivors;
mod tab_states;
mod told_right;
mod unclaimed;
mod unnoticed;
mod unopened_in_a_copy;
mod unreached;
mod unsaved;

/// A test's program is ended before the test is: a pane's jar outlives it.
const END: Duration = Duration::from_millis(500);

/// A program that adds its pid to `dir/pid` each time it starts, then
/// echoes what's typed.
fn marking(dir: &Path) -> String {
    format!("sh -c 'echo $$ >> {}; exec cat'", dir.join("pid").display())
}

/// The pid of each start `dir/pid` has seen, in order.
fn starts(dir: &Path) -> Vec<i32> {
    std::fs::read_to_string(dir.join("pid"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.trim().parse().ok())
        .collect()
}

fn alive(pid: i32) -> bool {
    crate::running::runs(pid)
}

/// Open a jarred tab running [`marking`], landed and started: its program's
/// pid and its jar's socket.
fn marked_tab(app: &mut App, dir: &Path) -> (i32, PathBuf) {
    tab_noting_its_pid(app, dir, &marking(dir))
}

/// [`marked_tab`], running `program`, which adds its pid to `dir/pid`.
fn tab_noting_its_pid(app: &mut App, dir: &Path, program: &str) -> (i32, PathBuf) {
    assert!(app.open_pane_tab_in(program, dir));
    land(app);
    eventually("its program started", || !starts(dir).is_empty());
    let socket = tabs(app).active().jar_socket().unwrap().to_path_buf();
    (starts(dir)[0], socket)
}

/// What the active tab shows.
fn screen(app: &mut App) -> String {
    app.drain_pane_output();
    tabs(app)
        .active()
        .with_screen(crate::pane::engine::TerminalScreen::contents)
}

/// What the active tab holds, its scrollback before its screen: a
/// stand-in's text longer than the pane's rows scrolls its first rows off,
/// so what a tab never says is read here, not on its screen alone.
fn held_text(app: &mut App) -> String {
    app.drain_pane_output();
    let lines = tabs(app)
        .active()
        .with_screen_mut(crate::ui::scrollback::lines_from_scrollback);
    lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether the active tab's stand-in shows its text, which its reader and
/// parser put on the screen after it has landed, and even after it closes.
fn has_its_text(app: &mut App) -> bool {
    !held_text(app).trim().is_empty()
}

fn end(app: &mut App) {
    if let Some(tabs) = app.runtime.project_mut().pane_tabs.as_mut() {
        tabs.active_mut().shutdown_reporting(END, || {});
    }
}

/// Where the test's place keeps the token of the jar at `socket`.
fn token_of(app: &App, socket: &Path) -> PathBuf {
    app.runtime
        .jar_place
        .as_ref()
        .unwrap()
        .tokens
        .join(socket.file_stem().unwrap())
}

fn owner_none(socket: &Path) -> bool {
    jar_says(socket, "owner").is_some_and(|o| o.starts_with("none"))
}

/// The active tab as a saved session records it, its jar at `socket`.
fn saved_tab(app: &mut App, dir: &Path, socket: &Path) -> crate::state::sessions::SavedTab {
    let info = tabs(app).active_info();
    crate::state::sessions::SavedTab {
        command: info.command.clone(),
        label: info.command.clone(),
        cwd: dir.to_path_buf(),
        agent_kind: crate::state::sessions::AgentKind::Other,
        agent_session_id: None,
        agent_session_name: None,
        codex_home: None,
        codex_home_unresolved: false,
        claude_home: None,
        claim_owner: String::new(),
        pane_id: info.id.clone(),
        agent_hint: None,
        unopened: false,
        jar_socket: Some(socket.to_path_buf()),
        live: None,
        jar_process: None,
        jar_program: None,
        program_state: crate::state::sessions::SavedProgramState::WrittenBefore,
        copy_of: None,
        built_by_spyc: false,
        remote: None,
        vim: None,
    }
}

/// Until the active tab's start has landed.
fn lands(app: &mut App) {
    eventually("the start to land", || {
        app.apply_pane_starts();
        !tabs(app).active().starting()
    });
}

/// Leave the tab's jar and program running with no owner, as a crash of
/// spyc does, the tab gone from this spyc. A start's stand-in has no
/// connection to sever, so its pane, which has, lands first.
fn crash_away(app: &mut App, socket: &Path) {
    lands(app);
    let gone = app.runtime.project_mut().pane_tabs.take().unwrap();
    gone.active().host.sever_jar();
    drop(gone);
    crate::patience::until_seen(
        "the jar has no owner",
        Duration::from_millis(20),
        || owner_none(socket),
        || described(socket),
    );
}

/// What the jar at `socket` answers a lookup, or why it gave no answer.
fn described(socket: &Path) -> String {
    match spyc_jar::client::describe(socket) {
        Ok(fields) => format!("the jar says {fields:?}"),
        Err(e) => format!("the jar gave no answer: {e:#}"),
    }
}

/// An owner's connection to the jar at `socket`, pinging so the jar keeps
/// it: its receiving half and its outbox, whose `close` ends it.
fn own(socket: &Path, token: &Path) -> (spyc_jar::client::Receiver, spyc_jar::client::Outbox) {
    let token = spyc_jar::client::read_token_file(token).unwrap();
    let (client, _) = spyc_jar::client::Client::connect(
        socket,
        spyc_jar::proto::Role::Owner,
        Duration::from_secs(20),
        &token,
    )
    .unwrap();
    client
        .split_queued(Duration::from_secs(1), Duration::from_secs(20))
        .unwrap()
}

/// Another spyc, as far as a jar can tell: a process of its own that owns
/// the jar at a socket until it is dropped.
struct OtherSpyc(std::process::Child);

impl OtherSpyc {
    fn owning(socket: &Path, token: &Path) -> Self {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "app::harness_tests::never_twice::own_a_jar_as_another_spyc",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("JAR_TEST_OWN", socket)
            .env("JAR_TEST_TOKEN", token)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .fork_spawn()
            .unwrap();
        let out = std::io::BufReader::new(child.stdout.take().unwrap());
        let owning = out
            .lines()
            .map_while(Result::ok)
            .any(|l| l.contains("owning the jar"));
        assert!(owning, "the other spyc never owned the jar");
        Self(child)
    }

    fn pid(&self) -> u32 {
        self.0.id()
    }

    /// Let go of the jar, the process still running.
    fn let_go(&mut self) {
        use std::io::Write as _;
        let stdin = self.0.stdin.as_mut().unwrap();
        stdin.write_all(b"x").unwrap();
        stdin.flush().unwrap();
    }
}

impl Drop for OtherSpyc {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Run by the tests here as another spyc, in a process of its own: own the
/// jar at `$JAR_TEST_OWN` with the token in `$JAR_TEST_TOKEN`, say so, and
/// hold it until standard input closes.
#[test]
#[ignore = "run by the tests here as another spyc, in a process of its own"]
fn own_a_jar_as_another_spyc() {
    use std::io::Write as _;
    let (Some(socket), Some(token)) = (
        std::env::var_os("JAR_TEST_OWN"),
        std::env::var_os("JAR_TEST_TOKEN"),
    ) else {
        return;
    };
    let owner = own(Path::new(&socket), Path::new(&token));
    println!("owning the jar");
    std::io::stdout().flush().unwrap();
    // A byte lets go of the jar; the end of standard input ends the process.
    let mut byte = [0u8];
    if std::io::stdin().read(&mut byte).is_ok_and(|n| n == 1) {
        owner.1.close();
        drop(owner);
        let _ = std::io::stdin().read(&mut byte);
    }
}

/// A restored tab whose jar another spyc owns, landed detached: the program's
/// pid, the jar's socket, and that spyc.
fn detached_for_another(app: &mut App, dir: &Path) -> (i32, PathBuf, OtherSpyc) {
    let tab = landed_detached(app, dir);
    app.drain_pane_output();
    tab
}

/// The same, no pass of the loop since: the end of its stand-in isn't read.
fn landed_detached(app: &mut App, dir: &Path) -> (i32, PathBuf, OtherSpyc) {
    let (first, socket) = marked_tab(app, dir);
    let saved = saved_tab(app, dir, &socket);
    let token = token_of(app, &socket);
    crash_away(app, &socket);
    let other = OtherSpyc::owning(&socket, &token);
    assert!(app.spawn_pane_tab(
        &saved.command,
        dir,
        super::super::pane_tabs::TabSlot::Append,
        None,
        Some(&saved),
        None,
    ));
    land(app);
    assert!(
        tabs(app).active().detached(),
        "premise: the tab is detached, its jar another spyc's"
    );
    (first, socket, other)
}

fn restart_asked(app: &App) -> bool {
    matches!(&app.state.mode, Mode::Prompting(p) if matches!(p.kind, PromptKind::RestartPane))
}

/// A tab whose link ended while a connection of this spyc's still held its
/// jar, as a stop and continue leaves one on Linux (the reader gone, its
/// connection not yet closed), is taken back once that connection has gone,
/// and never left detached for having met it. The test holds that connection
/// open, so the retake meets it whatever the order.
#[test]
fn a_retake_that_meets_this_spycs_old_connection_waits_for_it_to_go() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (program, socket) = marked_tab(&mut app, dir.path());
        let token = token_of(&app, &socket);
        tabs(&mut app).active().host.sever_jar();
        eventually("the tab's lease lapsed", || {
            app.drain_pane_output();
            tabs(&mut app).active().lease_lapsed()
        });
        eventually("the jar let that connection go", || owner_none(&socket));
        let (_rx, old) = own(&socket, &token);

        assert!(app.retake_lapsed_tabs());
        eventually("the retake met the old connection", || {
            app.runtime.pane_starts.wait(Duration::from_millis(20))
                || screen(&mut app).contains("last connection")
        });
        old.close();
        land(&mut app);
        assert!(
            tabs(&mut app).active().adopted(),
            "the tab was taken back once its old connection had gone: {}",
            tabs(&mut app)
                .active_info()
                .label
                .as_given(crate::pane::tabs::AsGiven::ForTest)
        );
        assert_eq!(
            tabs(&mut app).active().process_id(),
            u32::try_from(program).ok(),
            "the same program"
        );
        assert_eq!(starts(dir.path()), vec![program], "started once");
        end(&mut app);
    });
}

/// A tab whose jar is silent for longer than one welcome is waited for
/// (`ADOPT_WAIT`, 20 s) stays this spyc's to take back, and is taken back
/// once the jar answers, the same program.
#[test]
fn a_tab_whose_jar_is_silent_past_one_welcome_is_taken_back_once_it_answers() {
    use rustix::process::{Pid, Signal, kill_process};
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (program, socket) = marked_tab(&mut app, dir.path());
        let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
        let jar = Pid::from_raw(jar).unwrap();
        stop(jar);
        tabs(&mut app).active().host.sever_jar();
        eventually("the tab's lease lapsed", || {
            app.drain_pane_output();
            tabs(&mut app).active().lease_lapsed()
        });
        assert!(app.retake_lapsed_tabs());
        // The premise: silent past the one welcome a retake used to wait for.
        // The retake shows it (its stand-in says the jar hasn't answered), or
        // ends on it (its pane lands).
        let mut patience = crate::patience::Patience::new(
            "the wait in a_tab_whose_jar_is_silent_past_one_welcome_is_taken_back_once_it_answers",
        );
        loop {
            if app.runtime.pane_starts.wait(Duration::from_millis(50))
                || screen(&mut app).contains("hasn't answered")
            {
                break;
            }
            patience.tick(|| "never: the retake waited out a welcome".to_string());
        }
        kill_process(jar, Signal::CONT).unwrap();
        eventually("the tab was taken back once its jar answered", || {
            app.apply_pane_starts();
            app.retake_lapsed_tabs();
            app.drain_pane_output();
            tabs(&mut app).active().adopted()
        });
        assert_eq!(
            tabs(&mut app).active().process_id(),
            u32::try_from(program).ok(),
            "the same program"
        );
        assert_eq!(starts(dir.path()), vec![program], "started once");
        end(&mut app);
    });
}

/// `^a R` on a tab whose jar runs on (here one left detached, its other spyc
/// gone since) asks, and ends the program in the jar before it starts it
/// again: two never run at once.
#[test]
fn restarting_a_tab_whose_jar_runs_ends_its_program_there_first() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket, other) = detached_for_another(&mut app, dir.path());
        drop(other);
        eventually("the jar has no owner", || owner_none(&socket));

        app.restart_active_tab();
        let asked = restart_asked(&app);
        if asked {
            app.handle_key(key('y')).unwrap();
        }
        eventually("its program started again", || {
            app.apply_pane_starts();
            starts(dir.path()).len() == 2
        });
        assert!(
            !alive(first),
            "its program ran twice: {first} still ran when {:?} started",
            starts(dir.path())
        );
        assert!(asked, "^a R on a tab whose jar still runs asks first");
        end(&mut app);
    });
}

/// `^a R` on a tab whose jar another spyc owns is refused, saying who, and
/// nothing starts.
#[test]
fn restarting_a_tab_another_spyc_owns_is_refused_and_says_who() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, _socket, other) = detached_for_another(&mut app, dir.path());

        app.restart_active_tab();
        assert!(!restart_asked(&app), "refused, not asked");
        assert!(
            !tabs(&mut app).active().starting(),
            "nothing was started in the tab's place"
        );
        let flash = app.flash_text().unwrap_or_default();
        assert!(
            flash.contains(&other.pid().to_string()),
            "the refusal names the spyc that owns it: {flash:?}"
        );
        assert_eq!(starts(dir.path()), vec![first], "started once");
    });
}

/// A tab detached because another spyc owns its jar says so on its screen,
/// naming that spyc.
#[test]
fn a_tab_detached_for_another_spyc_says_so_on_its_screen() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (_first, _socket, other) = detached_for_another(&mut app, dir.path());
        let pid = other.pid().to_string();
        eventually("the tab says why it's detached", || {
            screen(&mut app).contains(&pid)
        });
    });
}

/// A restored tab whose saved id a live tab already holds keeps its record of
/// the jar, and isn't started again beside the program that jar still runs.
#[test]
fn a_restored_tab_whose_id_a_live_tab_holds_is_not_started_again() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket) = marked_tab(&mut app, dir.path());
        let saved = saved_tab(&mut app, dir.path(), &socket);
        assert!(app.open_restored_pane_tab(
            &saved.command,
            dir.path(),
            None,
            &saved,
            crate::pane::tabs::StartEnv::Project,
        ));
        land(&mut app);
        eventually("the restored tab started its program or didn't", || {
            !tabs(&mut app).active().jarred() || starts(dir.path()).len() == 2
        });
        assert_eq!(starts(dir.path()), vec![first], "its program ran twice");
        end(&mut app);
        tabs(&mut app).tabs_mut()[0]
            .pane
            .shutdown_reporting(END, || {});
    });
}

/// A retake closes the tab's old connection itself. The test keeps the old
/// link alive, as another of the pane's handles can, and ends the tab's
/// reader with the connection still open, as an interrupted read leaves it:
/// only the retake's own close lets the jar take the tab back.
#[test]
fn a_retake_closes_the_tabs_old_connection_itself() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (program, _socket) = marked_tab(&mut app, dir.path());
        let kept = tabs(&mut app).active().host.jar_signals();
        assert!(kept.is_some(), "premise: the tab's link");
        let host = &mut tabs(&mut app).active_mut().host;
        host.closed = true;
        host.exit_status = Some(portable_pty::ExitStatus::with_signal(
            crate::pane::jar::Lost::Held.label(),
        ));
        assert!(
            tabs(&mut app).active().lease_lapsed(),
            "premise: the lease lapsed, the connection open"
        );
        assert!(app.retake_lapsed_tabs());
        land(&mut app);
        assert!(
            tabs(&mut app).active().adopted(),
            "the tab was taken back: {}",
            tabs(&mut app)
                .active_info()
                .label
                .as_given(crate::pane::tabs::AsGiven::ForTest)
        );
        assert_eq!(
            tabs(&mut app).active().process_id(),
            u32::try_from(program).ok(),
            "the same program"
        );
        drop(kept);
        end(&mut app);
    });
}

/// A live tab whose jar ended its lease, its program killed since: taken
/// back, it shows how the program ended. A quit's signals start a program
/// again only in a session's restore (#2480), never in a live tab.
#[test]
fn a_lapsed_tab_whose_program_was_killed_shows_its_end() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket) = marked_tab(&mut app, dir.path());
        tabs(&mut app).active().host.sever_jar();
        eventually("the tab's lease lapsed", || {
            app.drain_pane_output();
            tabs(&mut app).active().lease_lapsed()
        });
        rustix::process::kill_process(
            rustix::process::Pid::from_raw(first).unwrap(),
            rustix::process::Signal::KILL,
        )
        .unwrap();
        eventually("its jar keeps its program's exit", || {
            jar_says(&socket, "exit").is_some()
        });
        assert!(app.retake_lapsed_tabs(), "premise: the tab is taken back");
        land(&mut app);
        let mut label = String::new();
        eventually("the tab to mark its end", || {
            app.drain_pane_output();
            tabs(&mut app).mark_exited();
            tabs(&mut app)
                .active_info()
                .label
                .as_given(crate::pane::tabs::AsGiven::ForTest)
                .clone_into(&mut label);
            label.ends_with(']') && !label.ends_with("[exited ?]")
        });
        assert!(
            label.ends_with("[exited signal 9]"),
            "the tab doesn't say how its program ended: {label}"
        );
        assert_eq!(starts(dir.path()), vec![first], "its program ran twice");
        end(&mut app);
    });
}

/// A restore with jars off and a live jar brings the tab back `[detached]`,
/// never started again, its screen saying why and what to do, and its record
/// of the jar kept for the next save.
#[test]
fn a_restore_with_jars_off_leaves_the_tab_detached_saying_why() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket) = left_in_its_jar_with_jars_off(&mut app, dir.path());
        assert_eq!(starts(dir.path()), vec![first], "its program ran twice");
        assert!(tabs(&mut app).active().detached(), "the tab is [detached]");
        assert_eq!(
            tabs(&mut app).active().jar_socket(),
            Some(socket.as_path()),
            "the tab keeps its record of the jar"
        );
        eventually("the screen says why and what to do", || {
            let shown = screen(&mut app);
            shown.contains("jars = false") && shown.contains("^a R")
        });
    });
}

/// With jars off, `^a R` on a tab restored `[detached]` asks, ends the
/// program in its jar and sees it gone, then starts it on a PTY of spyc's.
#[test]
fn restarting_with_jars_off_ends_the_program_in_its_jar_first() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, _socket) = left_in_its_jar_with_jars_off(&mut app, dir.path());
        assert!(
            tabs(&mut app).active().detached(),
            "premise: the tab is [detached]"
        );
        app.restart_active_tab();
        assert!(restart_asked(&app), "^a R asks first");
        app.handle_key(key('y')).unwrap();
        eventually("its program started again", || {
            app.apply_pane_starts();
            starts(dir.path()).len() == 2
        });
        assert!(
            !alive(first),
            "its program ran twice: {first} still ran when {:?} started",
            starts(dir.path())
        );
        assert!(!tabs(&mut app).active().jarred(), "started here, jars off");
        end(&mut app);
    });
}

/// A restore that finds its jar's socket gone while the jar runs (a cleaner
/// removed it; the jar binds it again a moment later) asks the jar's lock,
/// and never starts the program beside it. The jar is held stopped so it
/// can't bind its socket again before the restore asks.
#[test]
fn a_restored_tab_whose_jar_lost_its_socket_file_is_not_started_again() {
    use rustix::process::{Pid, Signal, kill_process};
    use std::os::unix::fs::PermissionsExt;
    let dir = short_dir();
    // The jar binds its socket again at its next look at it, which a debug
    // build takes this often rather than once a minute.
    let checking = dir.path().join("checking-jar");
    crate::fork_lock::write_file(
        &checking,
        format!(
            "#!/bin/sh\nSPYC_JAR_SOCKET_CHECK_MS=100 exec '{}' \"$@\"\n",
            built_jar().display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&checking, std::fs::Permissions::from_mode(0o755)).unwrap();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), checking, crate::pane::jar::place::HOLD);
        let (first, socket) = marked_tab(&mut app, dir.path());
        let saved = saved_tab(&mut app, dir.path(), &socket);
        let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
        let jar = Pid::from_raw(jar).unwrap();
        crash_away(&mut app, &socket);
        stop(jar);
        std::fs::remove_file(&socket).unwrap();
        assert!(app.spawn_pane_tab(
            &saved.command,
            dir.path(),
            super::super::pane_tabs::TabSlot::Append,
            None,
            Some(&saved),
            None,
        ));
        kill_process(jar, Signal::CONT).unwrap();
        land(&mut app);
        eventually("the tab was taken back or started again", || {
            app.drain_pane_output();
            tabs(&mut app).active().adopted() || starts(dir.path()).len() > 1
        });
        assert_eq!(starts(dir.path()), vec![first], "its program ran twice");
        end(&mut app);
    });
}

/// #1638: `^a R` on a tab whose jar still runs but has lost its socket file
/// (a cleaner removed it), the tab's own link to the jar gone, waits for the
/// jar to bind its socket again, then ends the program there and starts it
/// again. A jar binds a removed socket at its next socket check, once a
/// minute; the jar is held stopped past the restart's 20-second wait, as a
/// check that far off leaves it.
#[test]
fn restarting_a_tab_whose_jar_lost_its_socket_file_waits_for_it_to_come_back() {
    use rustix::process::{Pid, Signal, kill_process};
    use std::os::unix::fs::PermissionsExt;
    let dir = short_dir();
    // Once the jar runs again, it binds its socket at its next look at it,
    // which a debug build takes this often rather than once a minute.
    let checking = dir.path().join("checking-jar");
    crate::fork_lock::write_file(
        &checking,
        format!(
            "#!/bin/sh\nSPYC_JAR_SOCKET_CHECK_MS=100 exec '{}' \"$@\"\n",
            built_jar().display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&checking, std::fs::Permissions::from_mode(0o755)).unwrap();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), checking, crate::pane::jar::place::HOLD);
        let (first, socket) = marked_tab(&mut app, dir.path());
        let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
        let jar = Pid::from_raw(jar).unwrap();
        tabs(&mut app).active().host.sever_jar();
        eventually("the tab's lease lapsed", || {
            app.drain_pane_output();
            tabs(&mut app).active().lease_lapsed()
        });
        eventually("the jar let that connection go", || owner_none(&socket));
        stop(jar);
        std::fs::remove_file(&socket).unwrap();

        app.restart_active_tab();
        let asked = restart_asked(&app);
        if asked {
            app.handle_key(key('y')).unwrap();
            eventually("the restart began its wait on the jar", || {
                app.drain_pane_output();
                let shown = screen(&mut app);
                shown.contains("Ending its program") || shown.contains("socket has gone")
            });
            // The premise: the jar stays silent past the restart's own
            // 20-second wait, as a socket check that far off leaves it.
            std::thread::sleep(Duration::from_secs(25));
        }
        kill_process(jar, Signal::CONT).unwrap();
        assert!(asked, "^a R on a tab whose jar still runs asks first");
        eventually("the restart started its program again or gave up", || {
            app.apply_pane_starts();
            app.drain_pane_output();
            starts(dir.path()).len() == 2 || held_text(&mut app).contains("nothing was started")
        });
        let shown = held_text(&mut app);
        assert!(
            !shown.contains("nothing was started"),
            "the restart gave up while the jar's socket was gone: {shown:?}"
        );
        assert!(
            !alive(first),
            "its program ran twice: {first} still ran when {:?} started",
            starts(dir.path())
        );
        end(&mut app);
    });
}

/// A jarred tab left running in its jar, as a crash leaves it, then restored
/// by a spyc that runs tabs without jars: its program's pid and the jar's
/// socket, once the restore has landed one way or the other.
fn left_in_its_jar_with_jars_off(app: &mut App, dir: &Path) -> (i32, PathBuf) {
    let (first, socket) = marked_tab(app, dir);
    let saved = saved_tab(app, dir, &socket);
    crash_away(app, &socket);
    app.state.active_project_mut().config.pane.jars = false;
    assert!(app.spawn_pane_tab(
        &saved.command,
        dir,
        super::super::pane_tabs::TabSlot::Append,
        None,
        Some(&saved),
        None,
    ));
    eventually(
        "the restored tab started its program or was left to its jar",
        || {
            app.drain_pane_output();
            tabs(app).active().detached() || starts(dir).len() > 1
        },
    );
    (first, socket)
}

/// A tab whose jar this spyc has no token for says so, and `^a R` refuses
/// rather than offer to end a program it can't reach: nothing starts.
#[test]
fn a_tab_whose_jar_has_no_token_here_says_so_and_restart_refuses() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket) = marked_tab(&mut app, dir.path());
        let saved = saved_tab(&mut app, dir.path(), &socket);
        let token = token_of(&app, &socket);
        crash_away(&mut app, &socket);
        std::fs::remove_file(&token).unwrap();
        assert!(app.spawn_pane_tab(
            &saved.command,
            dir.path(),
            super::super::pane_tabs::TabSlot::Append,
            None,
            Some(&saved),
            None,
        ));
        land(&mut app);
        eventually("the tab says it has no token for its jar", || {
            screen(&mut app).contains("no token")
        });
        assert!(
            tabs(&mut app).active().detached(),
            "[detached], not a tab whose restart ends the program in its jar"
        );
        assert!(
            !held_text(&mut app).contains("^a R ends it"),
            "its screen promises what ^a R won't do: {}",
            held_text(&mut app)
        );
        app.restart_active_tab();
        assert!(!restart_asked(&app), "refused, not asked");
        assert!(!tabs(&mut app).active().starting(), "nothing was started");
        let flash = app.flash_text().unwrap_or_default();
        assert!(flash.contains("token"), "the refusal says why: {flash:?}");
        assert_eq!(starts(dir.path()), vec![first], "started once");
        // Nothing here owns the jar: end it and its program by hand.
        for key in ["program_pid", "pid"] {
            if let Some(pid) = jar_says(&socket, key).and_then(|p| p.parse().ok()) {
                crate::test_jars::signal_program(
                    rustix::process::Pid::from_raw(pid).unwrap(),
                    rustix::process::Signal::KILL,
                );
            }
        }
    });
}

/// A live tab's restart confirmed after its jar's token went still ends the
/// program first, over the tab's own connection, and then starts it: the
/// jar ending by itself needs no token.
#[test]
fn a_live_tabs_restart_whose_token_went_after_the_question_ends_then_starts() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket) = marked_tab(&mut app, dir.path());
        app.restart_active_tab();
        assert!(restart_asked(&app), "premise: ^a R asks");
        std::fs::remove_file(token_of(&app, &socket)).unwrap();
        app.handle_key(key('y')).unwrap();
        eventually("its program started again", || {
            app.apply_pane_starts();
            starts(dir.path()).len() == 2
        });
        assert!(!alive(first), "its program ran twice");
        end(&mut app);
    });
}

/// A jar ending takes its socket and lock file away before its process
/// exits. A restart that looked in that moment read a jar that "still runs
/// but can't be reached", started nothing, and left the tab `[not started]`
/// (CI's run of #1669). Its program ends while `^a R` asks, and its jar is
/// held there, a debug pause point, before the restart is confirmed, so the
/// restart's first look finds it so (#1695: confirmed first, the restart
/// could take the jar before it ended). Once the restart says it waits for
/// the jar to go and the jar goes, the tab starts again, once, and the
/// restarted tab's jar, which passes the point, goes with the test.
#[test]
fn a_restart_that_looks_as_its_jar_ends_starts_once_the_jar_has_gone() {
    let dir = short_dir();
    let fifo = dir.path().join("files-gone");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .fork_status()
            .unwrap()
            .success()
    );
    let held = super::jar_start::script(
        dir.path(),
        "held-jar",
        &format!(
            "SPYC_JAR_PAUSE=files-gone SPYC_JAR_PAUSE_DIR='{}' exec '{}' \"$@\"\n",
            dir.path().display(),
            built_jar().display()
        ),
    );
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), held, crate::pane::jar::place::HOLD);
        let (first, socket) = marked_tab(&mut app, dir.path());
        app.restart_active_tab();
        assert!(restart_asked(&app), "premise: ^a R asks");
        rustix::process::kill_process(
            rustix::process::Pid::from_raw(first).unwrap(),
            rustix::process::Signal::KILL,
        )
        .unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let opening = fifo.clone();
        std::thread::spawn(move || {
            let _ = tx.send(spyc_jar::pause::Gate::open(&opening));
        });
        spyc_jar::patience::install_hang_sampler();
        let holding = rx
            .recv_timeout(crate::patience::HANG_GUARD)
            .expect("hang guard, not a verdict: the jar never ended")
            .unwrap();
        // Only this jar stops there: the restarted tab's finds no FIFO.
        std::fs::remove_file(&fifo).unwrap();
        assert!(!socket.exists(), "premise: the jar's socket has gone");
        app.handle_key(key('y')).unwrap();
        // The restart looks while the jar is held with its files gone and its
        // process alive, and says it waits for the jar to go.
        eventually("the restart to wait on the ending jar", || {
            screen(&mut app).contains("waiting for it to go")
        });
        drop(holding);
        eventually("its program started again", || {
            app.apply_pane_starts();
            starts(dir.path()).len() == 2
        });
        assert!(!alive(first), "its program ran twice");
        let restarted = tabs(&mut app)
            .active()
            .host
            .jar_facts()
            .process
            .expect("the restarted tab's jar is known");
        end(&mut app);
        eventually("the restarted tab's jar to go with the test", || {
            !crate::pane::jar::runs(restarted)
        });
    });
}

/// A live tab's restart confirmed once its jar runs on with neither socket
/// nor lock file (stopped, its directory emptied, as a logout can leave it)
/// waits the restart's while for the jar to go, then refuses: it says the jar
/// can't be reached and starts nothing beside it.
#[test]
fn a_restart_whose_jar_runs_on_unreached_refuses_once_its_wait_runs_out() {
    use std::os::unix::fs::PermissionsExt;
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket) = marked_tab(&mut app, dir.path());
        let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
        let jar = rustix::process::Pid::from_raw(jar).unwrap();
        app.restart_active_tab();
        assert!(restart_asked(&app), "premise: ^a R asks");
        let _ended = Ended {
            jar,
            program: first,
        };
        stop(jar);
        let sockets = socket.parent().unwrap();
        std::fs::remove_dir_all(sockets).unwrap();
        std::fs::create_dir(sockets).unwrap();
        std::fs::set_permissions(sockets, std::fs::Permissions::from_mode(0o700)).unwrap();
        app.handle_key(key('y')).unwrap();
        eventually("the restart to refuse, its wait run out", || {
            app.apply_pane_starts();
            screen(&mut app).contains("can't be reached")
        });
        let shown = screen(&mut app);
        assert!(shown.contains("nothing was started"), "{shown}");
        app.apply_pane_starts();
        assert_eq!(starts(dir.path()), vec![first], "started beside its jar");
    });
}

/// Continues and ends a stopped jar, and its program, however the test
/// ends: a failing assertion would leave both behind, the jar stopped.
struct Ended {
    jar: rustix::process::Pid,
    program: i32,
}

impl Drop for Ended {
    fn drop(&mut self) {
        use rustix::process::{Signal, kill_process};
        let _ = kill_process(self.jar, Signal::CONT);
        let _ = kill_process(self.jar, Signal::KILL);
        if let Some(p) = rustix::process::Pid::from_raw(self.program) {
            let _ = kill_process(p, Signal::KILL);
        }
    }
}

/// Stop the jar `jar` and wait until every thread of it has stopped:
/// `kill` returns once the stop is sent, and a jar thread not yet stopped
/// can still act on what it has read, as its connection's thread did 233 µs
/// after one (#1792).
fn stop(jar: rustix::process::Pid) {
    rustix::process::kill_process(jar, rustix::process::Signal::STOP).unwrap();
    eventually("every thread of the jar to stop", || stopped(jar));
}

/// Whether every thread of process `pid` has stopped, as each
/// `/proc/<pid>/task/*/stat` says.
#[cfg(target_os = "linux")]
fn stopped(pid: rustix::process::Pid) -> bool {
    let Ok(threads) = std::fs::read_dir(format!("/proc/{}/task", pid.as_raw_nonzero())) else {
        return false;
    };
    threads
        .map(|t| {
            t.ok()
                .and_then(|t| std::fs::read_to_string(t.path().join("stat")).ok())
        })
        .all(|stat| {
            // The state follows the command, which is in parentheses and may hold any byte.
            stat.as_deref()
                .and_then(|s| s.rsplit_once(") "))
                .is_some_and(|(_, rest)| rest.starts_with(['T', 't']))
        })
}

/// Whether process `pid` has stopped, as its BSD status (`SSTOP`) says.
#[cfg(target_os = "macos")]
fn stopped(pid: rustix::process::Pid) -> bool {
    /// `SSTOP`, from `<sys/proc.h>`.
    const SSTOP: u32 = 4;
    libproc::proc_pid::pidinfo::<libproc::bsd_info::BSDInfo>(pid.as_raw_nonzero().get(), 0)
        .is_ok_and(|info| info.pbi_status == SSTOP)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
const fn stopped(_: rustix::process::Pid) -> bool {
    true
}

/// Whether the program in the jar at `socket` answers an owner: a
/// connection with the token at `token` types a line, and the program's
/// copy of it comes back, after the terminal's echo. False once the jar says
/// its program has ended, or can't be owned.
fn answers(socket: &Path, token: &Path) -> bool {
    use spyc_jar::proto::Msg;
    let token = spyc_jar::client::read_token_file(token).unwrap();
    let Ok((client, _)) = spyc_jar::client::Client::connect(
        socket,
        spyc_jar::proto::Role::Owner,
        Duration::from_secs(20),
        &token,
    ) else {
        return false;
    };
    let (mut rx, out) = client
        .split_queued(Duration::from_secs(1), Duration::from_secs(20))
        .unwrap();
    out.send(&Msg::Replay { from: u64::MAX }).unwrap();
    out.send(&Msg::Input {
        bytes: b"still here\n".to_vec(),
    })
    .unwrap();
    let mut seen = String::new();
    let mut patience = crate::patience::Patience::new("the program's copy of a line, or its exit");
    loop {
        match rx.recv(Duration::from_millis(100)) {
            Ok(Some(Msg::Output { offset, bytes })) => {
                let _ = out.send(&Msg::Ack {
                    offset: offset + bytes.len() as u64,
                });
                seen.push_str(&String::from_utf8_lossy(&bytes));
                if seen.matches("still here").count() >= 2 {
                    return true;
                }
            }
            Ok(Some(Msg::Exited { .. })) | Err(_) => return false,
            Ok(_) => {}
        }
        patience.tick(|| format!("it showed {seen:?}"));
    }
}

/// A restart that refuses sends the program nothing (#1792): the restart
/// above, refused, its jar stopped with neither socket nor lock file, once
/// the jar runs again and has read the tab's old connection to its end (it
/// says it has no owner), still holds the program, which answers. A restart
/// that sent its kill before deciding left it queued for the jar to act on
/// when it ran again.
#[test]
fn a_restart_that_refuses_sends_its_program_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        // Once it runs again, the jar binds its socket within a tenth of a second.
        let checking = checking_every(dir.path(), 100);
        let mut app = jar_app(dir.path(), checking, crate::pane::jar::place::HOLD);
        let (first, socket) = marked_tab(&mut app, dir.path());
        let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
        let token = token_of(&app, &socket);
        let scene = Relogin {
            first,
            socket: socket.clone(),
            jar,
        };
        app.restart_active_tab();
        assert!(restart_asked(&app), "premise: ^a R asks");
        stop(scene.jar_pid());
        let sockets = socket.parent().unwrap();
        std::fs::remove_dir_all(sockets).unwrap();
        std::fs::create_dir(sockets).unwrap();
        std::fs::set_permissions(sockets, std::fs::Permissions::from_mode(0o700)).unwrap();
        app.handle_key(key('y')).unwrap();
        eventually("the restart to refuse, its wait run out", || {
            app.apply_pane_starts();
            screen(&mut app).contains("can't be reached")
        });
        assert_eq!(starts(dir.path()), vec![first], "started beside its jar");
        rustix::process::kill_process(scene.jar_pid(), rustix::process::Signal::CONT).unwrap();
        eventually(
            "the jar to read the tab's old connection to its end, or to go",
            || owner_none(&socket) || !alive(jar),
        );
        assert!(
            alive(jar) && answers(&socket, &token),
            "a restart that refused ended its program"
        );
    });
}

/// A `spyc-jar` that stops once at its pause point `point` when the test
/// has made the FIFO this makes for it ([`reached`]), and notes each start
/// in `dir/jars` before it runs ([`jars_started`]).
fn pausing_at(dir: &Path, point: &str) -> PathBuf {
    fifo(&dir.join(point));
    pausing_jar(dir, point, "")
}

/// Make a FIFO at `path`.
fn fifo(path: &Path) {
    assert!(
        std::process::Command::new("mkfifo")
            .arg(path)
            .fork_status()
            .unwrap()
            .success()
    );
}

/// A `spyc-jar` run with `env` set that stops once at its pause point
/// `point` when the test has made its FIFO by then ([`fifo`]), and notes
/// each start's pid in `dir/jars` before it runs ([`jars_started`]).
fn pausing_jar(dir: &Path, point: &str, env: &str) -> PathBuf {
    super::jar_start::script(
        dir,
        "pausing-jar",
        &format!(
            "echo $$ >> '{}'\n{env} SPYC_JAR_PAUSE={point} SPYC_JAR_PAUSE_DIR='{}' exec '{}' \"$@\"\n",
            dir.join("jars").display(),
            dir.display(),
            built_jar().display()
        ),
    )
}

/// The pid of each jar [`pausing_jar`] has started, in order.
fn jar_pids(dir: &Path) -> Vec<i32> {
    std::fs::read_to_string(dir.join("jars"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.trim().parse().ok())
        .collect()
}

/// [`agent_in`], a Claude.
fn claude_in(dir: &Path) -> String {
    agent_in(dir, "claude")
}

/// A stand-in for `agent` in `dir`: notes each start's pid in `dir/pid`, then
/// echoes what's typed. Its command.
fn agent_in(dir: &Path, agent: &str) -> String {
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let body = format!("echo $$ >> '{}'\nexec cat\n", dir.join("pid").display());
    super::jar_start::script(&bin, agent, &body)
        .display()
        .to_string()
}

/// Everything spyc shows of the active tab: its label, the flash, and what
/// it holds.
fn all_shown(app: &mut App) -> String {
    let shown = held_text(app);
    let label = tabs(app).active_info().label.shown();
    format!("{label}\n{}\n{shown}", app.flash_text().unwrap_or_default())
}

/// Whether `shown` says the tab's program still runs, or may, however its
/// lines wrap: what a tab whose program was told to end never says.
fn says_it_may_still_run(shown: &str) -> bool {
    let bare: String = shown.split_whitespace().collect();
    bare.contains("stillruns") || bare.contains("maystillrun")
}

/// How many jars [`pausing_at`] has started: a launch waits for its jar,
/// so each start that landed has been noted.
fn jars_started(dir: &Path) -> usize {
    std::fs::read_to_string(dir.join("jars"))
        .unwrap_or_default()
        .lines()
        .count()
}

/// Wait for a jar to reach the pause point the FIFO at `fifo` names: it
/// stays there until the returned file is dropped. Only that jar stops
/// there: the FIFO goes, so a jar started after it finds none.
fn reached(fifo: &Path) -> spyc_jar::pause::Gate {
    let (tx, rx) = std::sync::mpsc::channel();
    let opening = fifo.to_path_buf();
    std::thread::spawn(move || {
        let _ = tx.send(spyc_jar::pause::Gate::open(&opening));
    });
    let mut got = None;
    crate::patience::until(
        "the jar to reach its pause point",
        Duration::from_millis(20),
        || {
            got = got.take().or_else(|| rx.try_recv().ok());
            got.is_some()
        },
    );
    let holding = got.expect("until returns once it has come").unwrap();
    std::fs::remove_file(fifo).unwrap();
    holding
}

/// Kill `jar`, stopped at a pause point, and let the point go once the jar
/// has ended. `kill` can return on macOS while the jar's threads still run,
/// and one let go then acts on the restart's kill it was stopped before.
fn killed_holding(jar: rustix::process::Pid, holding: spyc_jar::pause::Gate) {
    rustix::process::kill_process(jar, rustix::process::Signal::KILL).unwrap();
    eventually("the killed jar to have ended", || {
        !alive(jar.as_raw_nonzero().get())
    });
    drop(holding);
}

/// A live tab, `^a R` asked, its jar's pid and its program's token.
fn restart_asked_of(app: &mut App, dir: &Path) -> (Relogin, PathBuf) {
    let (first, socket) = marked_tab(app, dir);
    let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
    let token = token_of(app, &socket);
    app.restart_active_tab();
    assert!(restart_asked(app), "premise: ^a R asks");
    (Relogin { first, socket, jar }, token)
}

/// Once the jar of `scene` runs again, whether the program it held still
/// answers: the jar has read the restart's connection to its end (it says
/// it has no owner), so whatever was sent over it has been acted on.
fn still_answers(scene: &Relogin, token: &Path) -> bool {
    rustix::process::kill_process(scene.jar_pid(), rustix::process::Signal::CONT).unwrap();
    eventually(
        "the jar to read the restart's connection to its end, or to go",
        || owner_none(&scene.socket) || !alive(scene.jar),
    );
    alive(scene.jar) && answers(&scene.socket, token)
}

/// A live tab's restart whose jar doesn't answer the tab's own connection
/// (stopped, its socket in place) refuses before it sends its program
/// anything (#1792): once the jar runs again, the program still answers.
#[test]
fn a_restart_whose_jar_doesnt_answer_sends_its_program_nothing() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (scene, token) = restart_asked_of(&mut app, dir.path());
        stop(scene.jar_pid());
        app.handle_key(key('y')).unwrap();
        eventually("the restart to refuse", || {
            app.apply_pane_starts();
            screen(&mut app).contains("Its program still runs in its jar")
        });
        let shown = screen(&mut app);
        assert_eq!(
            starts(dir.path()),
            vec![scene.first],
            "started beside its jar"
        );
        assert!(
            still_answers(&scene, &token),
            "a restart that refused ended its program: {shown}"
        );
    });
}

/// A restart whose tab is closed while it waits for its jar to answer starts
/// nothing, and its program ends in its jar, as a closed tab's does.
#[test]
fn a_restart_closed_before_its_jar_answers_ends_its_program_and_starts_nothing() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (scene, _) = restart_asked_of(&mut app, dir.path());
        stop(scene.jar_pid());
        app.handle_key(key('y')).unwrap();
        eventually("the restart to begin", || {
            screen(&mut app).contains("Ending its program in its jar first")
        });
        app.close_active_tab_now();
        rustix::process::kill_process(scene.jar_pid(), rustix::process::Signal::CONT).unwrap();
        land(&mut app);
        eventually("the end to be done", || app.closes().going().is_empty());
        assert!(
            app.closes().wait().is_empty(),
            "its program wasn't seen to end"
        );
        assert!(!alive(scene.first), "its program runs on");
        assert_eq!(
            starts(dir.path()),
            vec![scene.first],
            "a closed restart started"
        );
    });
}

/// Once its kill is sent, a restart waits for the program to end however
/// long that takes, saying so, and never refuses on a timer: a jar held
/// before it acts on the kill is waited for, and once it lets the program
/// end, the program is started again, once.
#[test]
fn a_restart_that_has_sent_its_kill_waits_for_its_program_to_end() {
    let dir = short_dir();
    let jar = pausing_at(dir.path(), "signal-looked");
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
        let (scene, _) = restart_asked_of(&mut app, dir.path());
        app.handle_key(key('y')).unwrap();
        let holding = reached(&dir.path().join("signal-looked"));
        eventually("the restart to wait for its program, or to refuse", || {
            app.apply_pane_starts();
            let shown = held_text(&mut app);
            shown.contains("waiting for it to end") || shown.contains("nothing was started")
        });
        let shown = held_text(&mut app);
        assert!(
            !shown.contains("nothing was started"),
            "a restart refused once its kill was sent: {shown}"
        );
        drop(holding);
        eventually("its program started again", || {
            app.apply_pane_starts();
            starts(dir.path()).len() == 2
        });
        assert!(!alive(scene.first), "its program ran twice");
        let restarted = tabs(&mut app).active().host.jar_facts().process;
        end(&mut app);
        if let Some(restarted) = restarted {
            eventually("the restarted tab's jar to go with the test", || {
                !crate::pane::jar::runs(restarted)
            });
        }
    });
}

/// A restart whose tab is closed once its kill is sent starts nothing: the
/// kill stands, and the program ends, but no start follows it.
#[test]
fn a_restart_closed_once_its_kill_is_sent_starts_nothing() {
    let dir = short_dir();
    let jar = pausing_at(dir.path(), "signal-looked");
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
        let (scene, _) = restart_asked_of(&mut app, dir.path());
        app.handle_key(key('y')).unwrap();
        let holding = reached(&dir.path().join("signal-looked"));
        app.close_active_tab_now();
        drop(holding);
        land(&mut app);
        assert_eq!(
            jars_started(dir.path()),
            1,
            "a closed restart started a jar"
        );
        assert_eq!(
            starts(dir.path()),
            vec![scene.first],
            "a closed restart started"
        );
        eventually("its program to end, its kill standing", || {
            !alive(scene.first)
        });
    });
}

/// `^a x` as the user presses it, confirmed when it asks.
fn close_tab(app: &mut App) {
    app.close_active_tab();
    if matches!(&app.state.mode, Mode::Prompting(p) if matches!(p.kind, PromptKind::ClosePane)) {
        app.handle_key(key('y')).unwrap();
    }
}

/// `^a x` on a restart that has sent its kill closes the tab, the ordinary
/// way, and starts nothing: the close says the program was told to end and
/// its end wasn't seen, naming its jar, never only that a tab closed (#1792).
#[test]
fn a_restart_closed_once_its_kill_is_sent_says_so_and_names_its_jar() {
    let dir = short_dir();
    let jar = pausing_at(dir.path(), "signal-looked");
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
        let (scene, _) = restart_asked_of(&mut app, dir.path());
        app.handle_key(key('y')).unwrap();
        let holding = reached(&dir.path().join("signal-looked"));
        eventually("the restart to say it told its program to end", || {
            screen(&mut app).replace('\n', "").contains("told to end")
        });
        close_tab(&mut app);
        let said = app.flash_text().unwrap_or_default().to_string();
        drop(holding);
        land(&mut app);
        assert!(
            app.runtime.project().pane_tabs.is_none(),
            "^a x left the tab"
        );
        assert!(
            said.contains("told to end")
                && said.contains("wasn't seen")
                && said.contains(&scene.socket.display().to_string()),
            "{said}"
        );
        assert_eq!(
            jars_started(dir.path()),
            1,
            "a closed restart started a jar"
        );
        assert_eq!(
            starts(dir.path()),
            vec![scene.first],
            "a closed restart started"
        );
        eventually("its program to end, its kill standing", || {
            !alive(scene.first)
        });
    });
}

/// Once a restart's kill has gone and its end isn't seen, nothing the tab
/// shows says its program still runs, or may still run: its screen, its
/// label, the flash and the events say the kill was sent and the end wasn't
/// seen (client site C). Its jar dies holding the kill, unacted on.
#[test]
fn a_restart_whose_kill_went_never_says_its_program_still_runs() {
    let dir = short_dir();
    let jar = pausing_at(dir.path(), "signal-looked");
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
        let (scene, _) = restart_asked_of(&mut app, dir.path());
        app.handle_key(key('y')).unwrap();
        let holding = reached(&dir.path().join("signal-looked"));
        killed_holding(scene.jar_pid(), holding);
        eventually("the restart to start or refuse", || {
            app.apply_pane_starts();
            starts(dir.path()).len() > 1
                || held_text(&mut app)
                    .replace('\n', "")
                    .contains("nothing was started")
        });
        let mut shown = held_text(&mut app);
        shown.push_str(
            tabs(&mut app)
                .active_info()
                .label
                .as_given(crate::pane::tabs::AsGiven::ForTest),
        );
        if let Some(flash) = &app.state.flash {
            shown.push_str(&flash.text);
        }
        for event in app.state.events.take_pending() {
            shown.push_str(&event.text);
        }
        // A screen's line may break inside a phrase.
        let shown = shown.replace('\n', "");
        assert!(
            !shown.contains("still runs") && !shown.contains("may still run"),
            "{shown}"
        );
        assert!(shown.contains("told to end"), "{shown}");
    });
}

/// A live tab whose program ignores the hangup, restarted: its kill sent,
/// its jar killed holding it unacted on, and the restart landed, starting
/// nothing. The program's pid, which outlived the jar, and the jar's socket.
fn told_and_outlived(app: &mut App, dir: &Path) -> (i32, PathBuf) {
    let program = format!(
        "sh -c 'trap \"\" HUP; echo $$ >> {}; exec tail -f /dev/null'",
        dir.join("pid").display()
    );
    assert!(app.open_pane_tab_in(&program, dir));
    land(app);
    eventually("its program started", || !starts(dir).is_empty());
    let first = starts(dir)[0];
    let mut ends = Ends(vec![first]);
    let socket = tabs(app).active().jar_socket().unwrap().to_path_buf();
    let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
    app.restart_active_tab();
    assert!(restart_asked(app), "premise: ^a R asks");
    app.handle_key(key('y')).unwrap();
    let holding = reached(&dir.join("signal-looked"));
    let jar = rustix::process::Pid::from_raw(jar).unwrap();
    killed_holding(jar, holding);
    eventually("the restart to start or refuse", || {
        app.apply_pane_starts();
        starts(dir).len() > 1
            || held_text(app)
                .replace('\n', "")
                .contains("nothing was started")
    });
    // A copy it started ignores the hangup too, and would outlive the test.
    ends.0 = starts(dir);
    assert!(alive(first), "premise: the program outlived its jar");
    assert_eq!(starts(dir), vec![first], "premise: nothing started");
    // The stand-in's text is read before its end is, and until then the tab
    // counts as live, so `^a x` asks.
    eventually("the end of the stand-in to be read", || {
        app.drain_pane_output();
        tabs(app).active().exit_status().is_some()
    });
    std::mem::forget(ends);
    (first, socket)
}

/// A tab whose restart's kill went, its jar dying holding it unacted on,
/// while its program, which ignored the hangup, outlived the jar: the tab
/// isn't labelled `[detached]`, as its jar has gone, and neither `^a R`
/// again nor `:hooks on!`'s restart starts a second copy beside the
/// program, whose end nothing saw: they refuse, naming the program and the
/// `kill` that ends it (#1792, #2025).
#[test]
fn a_restart_after_a_kill_whose_end_wasnt_seen_starts_no_second_copy() {
    let dir = short_dir();
    let jar = pausing_at(dir.path(), "signal-looked");
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
        let (first, _socket) = told_and_outlived(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let label = tabs(&mut app)
            .active()
            .exit_status()
            .and_then(|s| s.signal().map(str::to_string));
        app.restart_active_tab();
        if restart_asked(&app) {
            app.handle_key(key('y')).unwrap();
        }
        let said = app.flash_text().unwrap_or_default().to_string();
        let began = tabs(&mut app).active().starting();
        if began {
            eventually("the second restart to start or refuse", || {
                app.apply_pane_starts();
                app.drain_pane_output();
                let tab = tabs(&mut app).active();
                starts(dir.path()).len() > 1 || (!tab.starting() && tab.exit_status().is_some())
            });
        }
        let _started = Ends(starts(dir.path()));
        let idx = tabs(&mut app).active_index();
        let mut wrong = Vec::new();
        if starts(dir.path()) != vec![first] || began {
            wrong.push(format!(
                "^a R started a second copy beside the program: {said}"
            ));
        } else if !names_what_outlived(&said, first) {
            wrong.push(format!("^a R refused without naming the program: {said}"));
        }
        if !app.refuses_restart_beside_its_jar(idx) {
            wrong.push(":hooks on!'s restart goes ahead beside the program".to_string());
        }
        if label.as_deref() == Some("detached") {
            wrong.push("a tab whose jar has gone is labelled [detached]".to_string());
        }
        assert!(wrong.is_empty(), "{}", wrong.join("; "));
    });
}

/// Another process holding the lock of the jar at a socket, as a jar does
/// while it runs, until it is dropped: spyc can't tell that jar has gone.
struct HeldLock(std::process::Child);

impl HeldLock {
    fn of(socket: &Path) -> Self {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "app::harness_tests::never_twice::hold_a_jars_lock",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("JAR_TEST_LOCK", spyc_jar::lock::path(socket))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .fork_spawn()
            .unwrap();
        let out = std::io::BufReader::new(child.stdout.take().unwrap());
        let holding = out
            .lines()
            .map_while(Result::ok)
            .any(|l| l.contains("holding the lock"));
        assert!(holding, "the lock was never held");
        Self(child)
    }
}

impl Drop for HeldLock {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Run by the tests here in a process of its own: hold the lock file at
/// `$JAR_TEST_LOCK`, say so, and keep it until standard input closes.
#[test]
#[ignore = "run by the tests here in a process of its own"]
fn hold_a_jars_lock() {
    use std::io::Write as _;
    let Some(lock) = std::env::var_os("JAR_TEST_LOCK") else {
        return;
    };
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(lock)
        .unwrap();
    rustix::fs::fcntl_lock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive).unwrap();
    println!("holding the lock");
    std::io::stdout().flush().unwrap();
    let _ = std::io::stdin().read(&mut [0u8]);
}

/// Once a restart's kill went and the program's end wasn't seen, while
/// nothing can tell the jar has gone (its lock is held), neither what `^a R`
/// asks nor what `:hooks on!`'s restart says claims the program still runs:
/// each says it was told to end and its end wasn't seen (#1792).
#[test]
fn once_its_kill_went_neither_r_nor_hooks_says_its_program_still_runs() {
    let dir = short_dir();
    let jar = pausing_at(dir.path(), "signal-looked");
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
        let (first, socket) = told_and_outlived(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let _lock = HeldLock::of(&socket);
        assert!(
            crate::pane::jar::held(Some(&socket), None).is_some(),
            "premise: nothing can tell the jar has gone"
        );
        app.restart_active_tab();
        let asked = match &app.state.mode {
            Mode::Prompting(p) => p.prefix.clone(),
            Mode::Normal => app.flash_text().unwrap_or_default().to_string(),
        };
        if restart_asked(&app) {
            app.handle_key(key('n')).unwrap();
        }
        let idx = tabs(&mut app).active_index();
        let refused = app.refuses_restart_beside_its_jar(idx);
        let hooks = app.flash_text().unwrap_or_default().to_string();
        assert!(refused, ":hooks on!'s restart goes ahead");
        assert_eq!(starts(dir.path()), vec![first], "a second copy started");
        for said in [&asked, &hooks] {
            assert!(
                !said.contains("still runs")
                    && !said.contains("runs on")
                    && !said.contains("may still run"),
                "{said}"
            );
            assert!(said.contains("told to end"), "{said}");
        }
    });
}

/// Once a restart's kill went and its end wasn't seen, a second restart of
/// the tab, confirmed while nothing can tell its jar has gone (its lock is
/// held) and the jar doesn't answer, starts nothing, and nothing it shows
/// says the program still runs: it was told to end and its end wasn't seen
/// (#1792).
#[test]
fn a_second_restart_once_a_kill_went_never_says_its_program_still_runs() {
    let dir = short_dir();
    let jar = pausing_at(dir.path(), "signal-looked");
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
        let (first, socket) = told_and_outlived(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let _lock = HeldLock::of(&socket);
        app.restart_active_tab();
        assert!(restart_asked(&app), "premise: ^a R asks");
        app.handle_key(key('y')).unwrap();
        // A stand-in reports its exit before its text is read: the wait is
        // for the text.
        eventually("the second restart to start or say why it didn't", || {
            app.apply_pane_starts();
            starts(dir.path()).len() > 1
                || held_text(&mut app)
                    .replace('\n', "")
                    .contains("told to end")
        });
        let _started = Ends(starts(dir.path()));
        let shown = format!(
            "{} {}",
            held_text(&mut app).replace('\n', ""),
            app.flash_text().unwrap_or_default()
        );
        assert_eq!(
            starts(dir.path()),
            vec![first],
            "a second copy started: {shown}"
        );
        assert!(
            !shown.contains("still run") && !shown.contains("runs on"),
            "{shown}"
        );
        assert!(shown.contains("told to end"), "{shown}");
    });
}

/// A restart whose jar goes once its kill is sent, before the program's
/// exit came over the tab's connection, starts nothing, and the tab says the
/// program was told to end and its end wasn't seen, never that it still
/// runs.
#[test]
fn a_restart_whose_jar_goes_before_its_programs_exit_starts_nothing_and_says_so() {
    let dir = short_dir();
    let jar = pausing_at(dir.path(), "signal-looked");
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
        let (scene, _) = restart_asked_of(&mut app, dir.path());
        app.handle_key(key('y')).unwrap();
        let holding = reached(&dir.path().join("signal-looked"));
        killed_holding(scene.jar_pid(), holding);
        landed(&mut app, dir.path());
        assert_eq!(
            starts(dir.path()),
            vec![scene.first],
            "started though its program's end wasn't seen"
        );
        eventually("the tab to say why nothing was started", || {
            held_text(&mut app).contains("told to end")
        });
        let shown = held_text(&mut app);
        assert!(
            shown.contains("told to end") && !shown.contains("still runs"),
            "{shown}"
        );
    });
}

/// A detached tab running `program`, which ignores the hangup, its jar
/// owned by no one, so its restart ends the program with this spyc's
/// token: its program's pid and its jar's socket.
fn detached_running(app: &mut App, dir: &Path, program: &str) -> (i32, PathBuf) {
    detached_running_saved(app, dir, program, false)
}

/// [`detached_running`], its session saved naming its program as a
/// process when `naming` (#1582).
fn detached_running_saved(
    app: &mut App,
    dir: &Path,
    program: &str,
    naming: bool,
) -> (i32, PathBuf) {
    assert!(app.open_pane_tab_in(program, dir));
    land(app);
    eventually("its program started", || !starts(dir).is_empty());
    let first = starts(dir)[0];
    let socket = tabs(app).active().jar_socket().unwrap().to_path_buf();
    let mut saved = saved_tab(app, dir, &socket);
    if naming {
        saved.jar_program = tabs(app).active().host.jar_facts().program();
        assert!(saved.jar_program.is_some(), "premise: its program is known");
    }
    let token = token_of(app, &socket);
    crash_away(app, &socket);
    let other = OtherSpyc::owning(&socket, &token);
    assert!(app.spawn_pane_tab(
        &saved.command,
        dir,
        super::super::pane_tabs::TabSlot::Append,
        None,
        Some(&saved),
        None,
    ));
    land(app);
    // The landing's text is read on its own thread: the tab is closed
    // once it has been read to its end.
    eventually("the detached tab's text read to its end", || {
        app.drain_pane_output();
        tabs(app).active().is_closed()
    });
    assert!(tabs(app).active().detached(), "premise: detached");
    drop(other);
    eventually("the jar has no owner", || owner_none(&socket));
    (first, socket)
}

/// The processes named, killed with the test however it ends.
struct Ends(Vec<i32>);

impl Drop for Ends {
    fn drop(&mut self) {
        for &pid in &self.0 {
            if let Some(pid) = rustix::process::Pid::from_raw(pid) {
                let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
            }
        }
    }
}

/// A restart that ends its program with this spyc's token, whose jar dies
/// holding the kill unacted on, starts nothing beside the program, which
/// outlives its jar: the tab says the program was told to end and its end
/// wasn't seen, never that it still runs (#1792).
#[test]
fn a_token_restart_whose_jar_dies_holding_its_kill_starts_nothing() {
    let dir = short_dir();
    let jar_bin = pausing_at(dir.path(), "signal-looked");
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), jar_bin, crate::pane::jar::place::HOLD);
        let program = format!(
            "sh -c 'trap \"\" HUP; echo $$ >> {}; exec tail -f /dev/null'",
            dir.path().join("pid").display()
        );
        let (first, socket) = detached_running(&mut app, dir.path(), &program);
        let _ends = Ends(vec![first]);
        let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
        app.restart_active_tab();
        if restart_asked(&app) {
            app.handle_key(key('y')).unwrap();
        }
        let holding = reached(&dir.path().join("signal-looked"));
        let jar = rustix::process::Pid::from_raw(jar).unwrap();
        killed_holding(jar, holding);
        eventually("the restart to start or refuse", || {
            app.apply_pane_starts();
            starts(dir.path()).len() > 1
                || held_text(&mut app)
                    .replace('\n', "")
                    .contains("nothing was started")
        });
        let _started = Ends(starts(dir.path()));
        let shown = held_text(&mut app).replace('\n', "");
        assert!(alive(first), "premise: the program outlived its jar");
        assert_eq!(
            starts(dir.path()),
            vec![first],
            "a second copy started beside the first: {shown}"
        );
        assert!(
            shown.contains("told to end") && !shown.contains("still runs"),
            "{shown}"
        );
    });
}

/// A restart that ends its program with this spyc's token, whose jar dies
/// once the kill has gone, taking its socket and lock file with it as a jar
/// that panics does, starts no second copy beside the program, which
/// ignored the hangup and outlived the jar: it refuses, naming the tab's
/// jar and `^a x`, since no welcome to this spyc named the program of a tab
/// restored `[detached]` (#1792).
#[test]
fn a_token_restart_whose_jar_dies_with_its_files_after_the_kill_starts_no_second_copy() {
    let dir = short_dir();
    let jar_bin = pausing_at(dir.path(), "signal-looked");
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), jar_bin, crate::pane::jar::place::HOLD);
        let program = format!(
            "sh -c 'trap \"\" HUP; echo $$ >> {}; exec tail -f /dev/null'",
            dir.path().join("pid").display()
        );
        let (first, socket) = detached_running_saved(&mut app, dir.path(), &program, true);
        let _ends = Ends(vec![first]);
        let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
        app.restart_active_tab();
        if restart_asked(&app) {
            app.handle_key(key('y')).unwrap();
        }
        let holding = reached(&dir.path().join("signal-looked"));
        // What a jar that panics leaves: neither its socket nor its lock.
        std::fs::remove_file(&socket).unwrap();
        std::fs::remove_file(spyc_jar::lock::path(&socket)).unwrap();
        let jar = rustix::process::Pid::from_raw(jar).unwrap();
        killed_holding(jar, holding);
        eventually("the restart to start or refuse", || {
            app.apply_pane_starts();
            starts(dir.path()).len() > 1
                || held_text(&mut app)
                    .replace('\n', "")
                    .contains("nothing was started")
        });
        let _started = Ends(starts(dir.path()));
        let mut shown = held_text(&mut app).replace('\n', "");
        for event in app.state.events.take_pending() {
            shown.push_str(" | ");
            shown.push_str(&event.text);
        }
        assert!(alive(first), "premise: the program outlived its jar");
        assert_eq!(
            starts(dir.path()),
            vec![first],
            "a second copy started beside the first: {shown}"
        );
        assert!(
            names_its_jar(&shown, &socket) && !shown.contains("still run"),
            "{shown}"
        );
    });
}

/// A tab labelled `[detached]` whose jar has since died, its program, which
/// ignored the hangup, outliving the jar: `^a R`, `:hooks on!` and `^a x`
/// each act on the jar as it is, not on the label decided when the tab landed
/// (#1792). The restarts refuse, naming the tab's jar and `^a x` (no welcome
/// here named the program), and start no second copy; the close starts
/// nothing and leaves the program running.
#[test]
fn r_hooks_and_x_on_a_detached_tab_whose_jar_died_act_on_the_jar_not_its_label() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let program = format!(
            "sh -c 'trap \"\" HUP; echo $$ >> {}; exec tail -f /dev/null'",
            dir.path().join("pid").display()
        );
        let (first, socket) = detached_running_saved(&mut app, dir.path(), &program, true);
        let _ends = Ends(vec![first]);
        let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
        let jar = rustix::process::Pid::from_raw(jar).unwrap();
        rustix::process::kill_process(jar, rustix::process::Signal::KILL).unwrap();
        eventually("the jar to have gone", || {
            crate::pane::jar::held(Some(&socket), None).is_none()
        });
        assert!(
            tabs(&mut app).active().detached(),
            "premise: labelled [detached]"
        );
        assert!(alive(first), "premise: the program outlived its jar");
        let tabs_before = tabs(&mut app).len();
        let mut wrong = Vec::new();

        app.restart_active_tab();
        let asked = restart_asked(&app);
        if asked {
            app.handle_key(key('n')).unwrap();
        }
        let r = app.flash_text().unwrap_or_default().to_string();
        if asked || !names_its_jar(&r, &socket) || tabs(&mut app).active().starting() {
            wrong.push(format!("^a R (asked: {asked}): {r}"));
        }

        let idx = tabs(&mut app).active_index();
        let refused = app.refuses_restart_beside_its_jar(idx);
        let hooks = app.flash_text().unwrap_or_default().to_string();
        if !refused || !names_its_jar(&hooks, &socket) {
            wrong.push(format!(":hooks on! (refused: {refused}): {hooks}"));
        }

        app.close_active_tab();
        let close_asked = matches!(app.state.mode, Mode::Prompting(_));
        if close_asked {
            app.handle_key(key('y')).unwrap();
        }
        let x = app.flash_text().unwrap_or_default().to_string();
        let left = app
            .runtime
            .project()
            .pane_tabs
            .as_ref()
            .map_or(0, crate::pane::tabs::PaneTabs::len);
        if close_asked || left != tabs_before - 1 || x.contains("still run") {
            wrong.push(format!(
                "^a x (asked: {close_asked}, tabs left {left}): {x}"
            ));
        }
        let _started = Ends(starts(dir.path()));
        if starts(dir.path()) != vec![first] {
            wrong.push(format!("a second copy started: {:?}", starts(dir.path())));
        }
        if !alive(first) {
            wrong.push("the close ended the program the refusals said it keeps".into());
        }
        assert!(wrong.is_empty(), "{}", wrong.join("; "));
    });
}

/// A live tab's restart ends its program over the tab's own connection,
/// then waits for its jar to go, saying so, before it starts anything: a
/// jar held as it ends (its files gone, its process not yet) is waited for,
/// and its program started again once it has gone.
#[test]
fn a_restart_over_its_tabs_own_connection_starts_once_its_jar_has_gone() {
    let dir = short_dir();
    let jar = pausing_at(dir.path(), "files-gone");
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
        let (scene, _) = restart_asked_of(&mut app, dir.path());
        app.handle_key(key('y')).unwrap();
        let holding = reached(&dir.path().join("files-gone"));
        eventually("the restart to wait for its jar to go, or to start", || {
            app.apply_pane_starts();
            screen(&mut app).contains("waiting for its jar to go") || starts(dir.path()).len() > 1
        });
        assert_eq!(
            starts(dir.path()),
            vec![scene.first],
            "started beside its jar"
        );
        drop(holding);
        eventually("its program started again", || {
            app.apply_pane_starts();
            starts(dir.path()).len() == 2
        });
        assert!(!alive(scene.first), "its program ran twice");
        let restarted = tabs(&mut app).active().host.jar_facts().process;
        end(&mut app);
        if let Some(restarted) = restarted {
            eventually("the restarted tab's jar to go with the test", || {
                !crate::pane::jar::runs(restarted)
            });
        }
    });
}

/// A detached tab's restart confirmed after its jar's token went (a
/// cleaner, another spyc's `--remove`) can't end the program there: the tab
/// stays `[detached]`, its screen says why and promises nothing `^a R`
/// won't do, and nothing starts.
#[test]
fn a_detached_tabs_restart_whose_token_went_after_the_question_starts_nothing_and_says_why() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket, mut other) = detached_for_another(&mut app, dir.path());
        other.let_go();
        eventually("the jar has no owner", || owner_none(&socket));
        app.restart_active_tab();
        assert!(restart_asked(&app), "premise: ^a R asks");
        std::fs::remove_file(token_of(&app, &socket)).unwrap();
        app.handle_key(key('y')).unwrap();
        // Past the restart's own wait for the jar to end (`END_HELD_WAIT`).
        let mut patience = crate::patience::Patience::new(
            "the wait in a_detached_tabs_restart_whose_token_went_after_the_question_starts_nothing_and_says_why",
        );
        while !screen(&mut app).contains("no token") {
            patience.tick(|| "never: the tab says it has no token for its jar".to_string());
            app.apply_pane_starts();
            app.drain_pane_output();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(tabs(&mut app).active().detached(), "the tab is [detached]");
        assert!(
            !held_text(&mut app).contains("^a R ends it"),
            "its screen promises what ^a R won't do: {}",
            held_text(&mut app)
        );
        assert_eq!(starts(dir.path()), vec![first], "started once");
    });
}

/// A restored tab whose jar nothing can tell about (a socket's path with no
/// lock and nothing answering) isn't started, says so, and `^a R` refuses
/// rather than start it beside a jar that may still run.
#[test]
fn a_tab_whose_jar_cant_be_told_about_says_so_and_restart_refuses() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let unknown = dir.path().join("unknown.sock");
        std::fs::write(&unknown, "").unwrap();
        let command = marking(dir.path());
        let saved = crate::state::sessions::SavedTab {
            command: command.clone(),
            label: command.clone(),
            cwd: dir.path().to_path_buf(),
            agent_kind: crate::state::sessions::AgentKind::Other,
            agent_session_id: None,
            agent_session_name: None,
            codex_home: None,
            codex_home_unresolved: false,
            claude_home: None,
            claim_owner: String::new(),
            pane_id: uuid::Uuid::now_v7().to_string(),
            agent_hint: None,
            unopened: false,
            jar_socket: Some(unknown),
            live: None,
            jar_process: None,
            jar_program: None,
            program_state: crate::state::sessions::SavedProgramState::WrittenBefore,
            copy_of: None,
            built_by_spyc: false,
            remote: None,
            vim: None,
        };
        assert!(app.spawn_pane_tab(
            &command,
            dir.path(),
            super::super::pane_tabs::TabSlot::Append,
            None,
            Some(&saved),
            None,
        ));
        land(&mut app);
        eventually("the tab started or said it can't tell", || {
            screen(&mut app).contains("Can't tell") || !starts(dir.path()).is_empty()
        });
        assert!(starts(dir.path()).is_empty(), "its program was started");
        app.restart_active_tab();
        assert!(!restart_asked(&app), "refused, not asked");
        assert!(!tabs(&mut app).active().starting(), "nothing was started");
        let flash = app.flash_text().unwrap_or_default();
        assert!(
            flash.contains("can't tell"),
            "the refusal says why: {flash:?}"
        );
    });
}

/// `^a R`'s refusal asks the jar, not what this spyc saw at the restore: a
/// spyc that owned the tab's jar then and has let go since, though it still
/// runs, no longer keeps `^a R` from asking.
#[test]
fn restarting_a_tab_whose_other_spyc_let_go_asks() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket, mut other) = detached_for_another(&mut app, dir.path());
        other.let_go();
        eventually("the jar has no owner", || owner_none(&socket));
        app.restart_active_tab();
        assert!(
            restart_asked(&app),
            "^a R asks, the jar's other spyc gone: {:?}",
            app.flash_text()
        );
        app.handle_key(key('n')).unwrap();
        assert_eq!(starts(dir.path()), vec![first], "started once");
    });
}

/// A jar whose socket directory went and came back, empty, between two of its
/// checks, as a logout and a login within a minute leave it on Linux. The jar
/// runs, but there's no socket and no lock file. Its program's pid and the
/// jar's are ended when the test is, however it ends.
struct Relogin {
    first: i32,
    socket: PathBuf,
    jar: i32,
}

impl Drop for Relogin {
    fn drop(&mut self) {
        use rustix::process::{Pid, Signal, kill_process};
        if let Some(p) = Pid::from_raw(self.first) {
            crate::test_jars::signal_program(p, Signal::KILL);
        }
        if let Some(p) = Pid::from_raw(self.jar) {
            crate::test_jars::ended_or_gone(kill_process(p, Signal::KILL), "the jar", p);
        }
    }
}

impl Relogin {
    fn jar_pid(&self) -> rustix::process::Pid {
        rustix::process::Pid::from_raw(self.jar).unwrap()
    }
}

/// A `spyc-jar` that looks at its socket and lock file every `ms`, a debug
/// build's knob, from its first look on.
fn checking_every(dir: &Path, ms: u64) -> PathBuf {
    super::jar_start::script(
        dir,
        "checking-jar",
        &format!(
            "SPYC_JAR_SOCKET_FIRST_CHECK_MS={ms} SPYC_JAR_SOCKET_CHECK_MS={ms} exec '{}' \"$@\"\n",
            built_jar().display()
        ),
    )
}

/// No look of the jar's falls inside a test.
const NO_CHECK_MS: u64 = 3_600_000;

/// A jarred tab, saved, its spyc crashed, then its jar's socket directory
/// removed and made again, empty and `0700`, before the jar looks again. With
/// `stopped`, the jar is held stopped meanwhile, so it can't look again until
/// the test lets it.
fn relogin(app: &mut App, dir: &Path, stopped: bool) -> Relogin {
    let tab = marked_tab(app, dir);
    relogin_of(app, tab, stopped)
}

/// [`relogin`] of the open tab whose program's pid and jar's socket are given.
fn relogin_of(app: &mut App, (first, socket): (i32, PathBuf), stopped: bool) -> Relogin {
    use std::os::unix::fs::PermissionsExt;
    let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
    let scene = Relogin { first, socket, jar };
    let mut saved = app.build_manifest();
    left_by_a_gone_spyc(&mut saved);
    crate::state::sessions::save_session(&saved).unwrap();
    crash_away(app, &scene.socket);
    if stopped {
        stop(scene.jar_pid());
    }
    let sockets = scene.socket.parent().unwrap();
    std::fs::remove_dir_all(sockets).unwrap();
    std::fs::create_dir(sockets).unwrap();
    std::fs::set_permissions(sockets, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(
        crate::pane::jar::place::socket_state(&scene.socket),
        crate::pane::jar::place::SocketState::Missing,
        "premise: no socket and no lock file, the jar running"
    );
    assert!(alive(scene.jar), "premise: the jar runs");
    scene
}

/// The session saved last, read back from its file.
fn saved_session() -> crate::state::sessions::Manifest {
    crate::state::sessions::load_manifests()
        .into_iter()
        .max_by_key(|m| m.epoch_secs)
        .expect("premise: a saved session")
}

/// The restored tab once its start has landed one way or the other: left
/// to its jar, or its program started a second time. A tab that landed
/// running isn't enough, since its program notes its start a moment later.
fn landed(app: &mut App, dir: &Path) {
    land(app);
    eventually(
        "the restored tab started its program or was left to its jar",
        || {
            app.drain_pane_output();
            let tab = tabs(app).active();
            (!tab.starting() && tab.detached()) || starts(dir).len() > 1
        },
    );
}

/// What a restored tab whose jar runs but can't be reached shows.
fn says_unreached(app: &mut App, jar: i32) {
    eventually(
        "the screen says the jar runs but can't be reached, and what ^a R does",
        || {
            let shown = screen(app);
            shown.contains("can't be reached")
                && shown.contains(&jar.to_string())
                && shown.contains("^a R")
        },
    );
}

/// A restore that finds no socket and no lock file for a tab whose saved jar
/// still runs leaves the tab detached, saying so, and never starts its
/// program a second time.
#[test]
fn a_restore_after_a_quick_relogin_never_starts_the_program_twice() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let checking = checking_every(dir.path(), NO_CHECK_MS);
        let mut app = jar_app(dir.path(), checking, crate::pane::jar::place::HOLD);
        let scene = relogin(&mut app, dir.path(), false);
        app.restore_session(&saved_session());
        landed(&mut app, dir.path());
        assert_eq!(
            starts(dir.path()),
            vec![scene.first],
            "its program ran twice"
        );
        assert!(alive(scene.first), "its program was ended");
        assert!(tabs(&mut app).active().detached(), "the tab is [detached]");
        says_unreached(&mut app, scene.jar);
    });
}

/// A spyc in its session's own jar restores the session it was handed the
/// same way.
#[test]
fn a_session_jars_restore_after_a_quick_relogin_never_starts_the_program_twice() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let checking = checking_every(dir.path(), NO_CHECK_MS);
        let mut app = jar_app(dir.path(), checking, crate::pane::jar::place::HOLD);
        app.state.session_name = Some("ANISE".into());
        let scene = relogin(&mut app, dir.path(), false);
        app.runtime.own_jar = Some(crate::pane::jar::session::OwnJar::named(
            "ANISE",
            dir.path().join("ANISE.sock"),
        ));
        let _ = app.restore_own_session_here();
        assert!(
            app.runtime.project().pane_tabs.is_some(),
            "premise: the session jar's spyc restored the session"
        );
        landed(&mut app, dir.path());
        assert_eq!(
            starts(dir.path()),
            vec![scene.first],
            "its program ran twice"
        );
        assert!(alive(scene.first), "its program was ended");
        assert!(tabs(&mut app).active().detached(), "the tab is [detached]");
        says_unreached(&mut app, scene.jar);
    });
}

/// `^a R` on a restored tab whose jar runs but can't be reached refuses and
/// starts nothing; once the jar answers again, it takes the tab back, its
/// program untouched.
#[test]
fn restarting_a_tab_whose_jar_cant_be_reached_retries_the_take_back() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let checking = checking_every(dir.path(), 100);
        let mut app = jar_app(dir.path(), checking, crate::pane::jar::place::HOLD);
        let scene = relogin(&mut app, dir.path(), true);
        app.restore_session(&saved_session());
        landed(&mut app, dir.path());
        assert_eq!(
            starts(dir.path()),
            vec![scene.first],
            "its program ran twice"
        );

        app.restart_active_tab();
        assert!(!restart_asked(&app), "refused, not asked");
        let flash = app.flash_text().unwrap_or_default().to_string();
        assert!(
            flash.contains("can't be reached"),
            "the refusal says why: {flash:?}"
        );
        app.apply_pane_starts();
        assert_eq!(
            starts(dir.path()),
            vec![scene.first],
            "^a R started it beside its jar"
        );

        rustix::process::kill_process(scene.jar_pid(), rustix::process::Signal::CONT).unwrap();
        eventually("the jar's socket is back", || {
            crate::pane::jar::place::socket_state(&scene.socket)
                == crate::pane::jar::place::SocketState::Live
        });
        app.restart_active_tab();
        assert!(
            !restart_asked(&app),
            "a take-back asks nothing: {:?}",
            app.flash_text()
        );
        eventually("the tab was taken back or started again", || {
            app.apply_pane_starts();
            app.drain_pane_output();
            tabs(&mut app).active().adopted() || starts(dir.path()).len() > 1
        });
        assert_eq!(
            starts(dir.path()),
            vec![scene.first],
            "its program ran twice"
        );
        assert_eq!(
            tabs(&mut app).active().process_id(),
            u32::try_from(scene.first).ok(),
            "the same program"
        );
        end(&mut app);
    });
}

/// A program that ignores the hangup, adding its pid to `dir/pid` as it
/// starts: one that outlives its jar.
fn hup_ignoring(dir: &Path) -> String {
    format!(
        "sh -c 'trap \"\" HUP; echo $$ >> {}; exec tail -f /dev/null'",
        dir.join("pid").display()
    )
}

/// A live tab running [`hup_ignoring`], landed and started: its program's
/// pid, its jar's socket, and the jar.
fn hup_tab(app: &mut App, dir: &Path) -> (i32, PathBuf, rustix::process::Pid) {
    assert!(app.open_pane_tab_in(&hup_ignoring(dir), dir));
    land(app);
    eventually("its program started", || !starts(dir).is_empty());
    let socket = tabs(app).active().jar_socket().unwrap().to_path_buf();
    let jar: i32 = jar_says(&socket, "pid").unwrap().parse().unwrap();
    (
        starts(dir)[0],
        socket,
        rustix::process::Pid::from_raw(jar).unwrap(),
    )
}

/// The jar at `socket` ends as one that panics does: its socket and lock
/// file go, then its process.
fn panics_away(socket: &Path, jar: rustix::process::Pid) {
    let _ = std::fs::remove_file(socket);
    let _ = std::fs::remove_file(spyc_jar::lock::path(socket));
    let _ = rustix::process::kill_process(jar, rustix::process::Signal::KILL);
}

/// Once the active tab's start has started a second copy or landed saying
/// why nothing was started: what the tab, its flash and the events show,
/// its scrollback and screen's lines joined. A stand-in reports its exit
/// before its text is read, so the wait is for the text.
fn settled_shows(app: &mut App, dir: &Path) -> String {
    eventually("the restart to start or say why it didn't", || {
        app.apply_pane_starts();
        starts(dir).len() > 1
            || held_text(app)
                .replace('\n', "")
                .contains("nothing was started")
    });
    let mut shown = held_text(app).replace('\n', "");
    shown.push_str(" | ");
    shown.push_str(app.flash_text().unwrap_or_default());
    for event in app.state.events.take_pending() {
        shown.push_str(" | ");
        shown.push_str(&event.text);
    }
    shown
}

/// Whether `said` is a refusal naming the tab's jar at `socket` and the way
/// out, `^a x`, as one beside a program nothing names says (#1792). Read
/// without whitespace, so a screen's wrapping doesn't hide it.
fn names_its_jar(said: &str, socket: &Path) -> bool {
    let said: String = said.split_whitespace().collect();
    said.contains(&socket.display().to_string()) && said.contains("^ax")
}

/// Whether `said` is a restart's refusal beside what outlived a lost jar,
/// naming the program `pid` (#1582).
fn names_what_outlived(said: &str, pid: i32) -> bool {
    said.contains(&format!("kill {pid}"))
        && said.contains(&format!("pid {pid}:"))
        && said.contains("outlived this tab's lost jar")
}

/// `^a R` asked on a live tab whose jar then dies as one that panics does,
/// its program outliving it: `y` starts no second copy beside the program,
/// and refuses, naming it (#1792, #1582).
#[test]
fn a_restart_confirmed_once_its_jar_died_starts_no_second_copy() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket, jar) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        app.restart_active_tab();
        assert!(restart_asked(&app), "premise: ^a R asks");
        panics_away(&socket, jar);
        eventually("the tab to see its jar gone", || {
            app.drain_pane_output();
            tabs(&mut app).active().exit_status().is_some()
        });
        assert!(alive(first), "premise: the program outlived its jar");
        app.handle_key(key('y')).unwrap();
        let shown = settled_shows(&mut app, dir.path());
        let _started = Ends(starts(dir.path()));
        assert_eq!(
            starts(dir.path()),
            vec![first],
            "a second copy started beside the program: {shown}"
        );
        assert!(names_what_outlived(&shown, first), "{shown}");
    });
}

/// `^a R` asked on a tab whose restart's kill went, its end unseen, while
/// nothing could tell its jar had gone (its lock held); the jar is seen
/// gone before `y`, the program outliving it: `y` starts no second copy, and
/// refuses, naming it (#1792, #1582).
#[test]
fn a_told_tabs_restart_confirmed_once_its_jar_is_seen_gone_starts_no_second_copy() {
    let dir = short_dir();
    let jar = pausing_at(dir.path(), "signal-looked");
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
        let (first, socket) = told_and_outlived(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        let lock = HeldLock::of(&socket);
        app.restart_active_tab();
        assert!(restart_asked(&app), "premise: ^a R asks");
        drop(lock);
        eventually("nothing holds the jar", || {
            crate::pane::jar::held(Some(&socket), None).is_none()
        });
        assert!(alive(first), "premise: the program outlived its jar");
        app.handle_key(key('y')).unwrap();
        let shown = settled_shows(&mut app, dir.path());
        let _started = Ends(starts(dir.path()));
        assert_eq!(
            starts(dir.path()),
            vec![first],
            "a second copy started beside the program: {shown}"
        );
        assert!(names_what_outlived(&shown, first), "{shown}");
    });
}

/// A restart of a live tab whose jar is stopped, so it waits on the jar's
/// answer; the jar then goes before any kill went, as `gone` ends it, its
/// program outliving it. Nothing starts beside the program: the restart
/// refuses, naming it (#1792, #1582). With `hooks`, the restart is
/// `:hooks on!`'s, which asks nothing.
fn a_restart_whose_jar_goes_before_its_kill(hooks: bool, gone: fn(&Path, rustix::process::Pid)) {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket, jar) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        if hooks {
            stop(jar);
            let idx = tabs(&mut app).active_index();
            assert!(
                !app.refuses_restart_beside_its_jar(idx),
                "premise: :hooks on! goes ahead on a live tab"
            );
            let cmd = tabs(&mut app).active_info().command.clone();
            assert!(app.spawn_agent_into_tab(idx, &cmd, dir.path(), None));
        } else {
            app.restart_active_tab();
            assert!(restart_asked(&app), "premise: ^a R asks");
            stop(jar);
            app.handle_key(key('y')).unwrap();
        }
        eventually("the restart to wait on its jar", || {
            app.apply_pane_starts();
            screen(&mut app).contains("Ending its program in its jar first")
        });
        assert!(tabs(&mut app).active().starting(), "premise: still waiting");
        gone(&socket, jar);
        let shown = settled_shows(&mut app, dir.path());
        let _started = Ends(starts(dir.path()));
        assert!(alive(first), "premise: the program outlived its jar");
        assert_eq!(
            starts(dir.path()),
            vec![first],
            "a second copy started beside the program: {shown}"
        );
        assert!(names_what_outlived(&shown, first), "{shown}");
    });
}

/// The jar `jar` killed, its socket left in place.
fn killed(_: &Path, jar: rustix::process::Pid) {
    let _ = rustix::process::kill_process(jar, rustix::process::Signal::KILL);
}

/// The jar ends as one that panics does.
#[test]
fn a_restart_whose_jar_panics_before_its_kill_starts_no_second_copy() {
    a_restart_whose_jar_goes_before_its_kill(false, panics_away);
}

/// The jar is killed, its socket left stale.
#[test]
fn a_restart_whose_jar_is_killed_before_its_kill_starts_no_second_copy() {
    a_restart_whose_jar_goes_before_its_kill(false, killed);
}

/// `:hooks on!`'s restart, the jar ending as one that panics does.
#[test]
fn a_hooks_restart_whose_jar_panics_before_its_kill_starts_no_second_copy() {
    a_restart_whose_jar_goes_before_its_kill(true, panics_away);
}

/// Whether `pid` runs: there and not a zombie, its start readable.
fn runs(pid: i32) -> bool {
    u32::try_from(pid).is_ok_and(|pid| crate::pane::jar::process_of(pid).is_some())
}

/// A tab whose jar still runs never starts its program twice, through
/// App's start: a restart whose jar goes before its kill went
/// (`jar::GoneFirst`) looks for what the program left as it starts. While
/// the program, which ignored the hangup, outlives the jar, nothing starts
/// beside it; once it has gone, the next restart starts the tab, one copy
/// (#1910). The jar's half is
/// `jar::tests::a_tab_whose_jar_still_runs_never_starts_its_program_twice`.
#[test]
fn a_restart_whose_jar_went_first_never_runs_two_copies_and_then_starts() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, socket, jar) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        app.restart_active_tab();
        assert!(restart_asked(&app), "premise: ^a R asks");
        stop(jar);
        app.handle_key(key('y')).unwrap();
        eventually("the restart to wait on its jar", || {
            app.apply_pane_starts();
            held_text(&mut app).contains("Ending its program in its jar first")
        });
        killed(&socket, jar);
        let shown = settled_shows(&mut app, dir.path());
        assert!(runs(first), "premise: the program outlived its jar");
        assert_eq!(
            starts(dir.path()),
            vec![first],
            "a second copy started beside the program: {shown}"
        );

        rustix::process::kill_process(
            rustix::process::Pid::from_raw(first).unwrap(),
            rustix::process::Signal::KILL,
        )
        .unwrap();
        eventually("the first copy to have gone", || !runs(first));
        app.restart_active_tab();
        if restart_asked(&app) {
            app.handle_key(key('y')).unwrap();
        }
        // Settled, not only started: a second start of the one restart shows.
        eventually("the restart to start the tab or refuse", || {
            app.apply_pane_starts();
            !tabs(&mut app).active().starting()
                && (starts(dir.path()).len() > 1
                    || held_text(&mut app)
                        .replace('\n', "")
                        .contains("nothing was started"))
        });
        let all = starts(dir.path());
        let _started = Ends(all.clone());
        assert_eq!(
            all.len(),
            2,
            "once the first copy had gone, ^a R didn't start the tab once: {}",
            held_text(&mut app).replace('\n', "")
        );
        assert!(
            !runs(first) && runs(all[1]),
            "of {all:?}, only the second copy runs"
        );
    });
}

/// A restart's worker that stops once its kill went (a test's fault, as a
/// panic stops it) leaves the tab saying its program was told to end and
/// its end wasn't seen, and keeping that the kill went, never `[not started]`
/// (#1792).
#[test]
fn a_restart_whose_worker_stops_once_its_kill_went_keeps_the_kill() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (scene, _) = restart_asked_of(&mut app, dir.path());
        crate::pane::jar::STOPS_ONCE_TOLD
            .lock()
            .unwrap()
            .push(scene.socket.clone());
        app.handle_key(key('y')).unwrap();
        let shown = settled_shows(&mut app, dir.path());
        let tab = tabs(&mut app).active();
        let label = tab
            .exit_status()
            .and_then(|s| s.signal().map(str::to_string));
        let told = tab.host.jar_facts().told_to_end;
        assert_eq!(
            starts(dir.path()),
            vec![scene.first],
            "a second copy: {shown}"
        );
        assert!(told, "the tab lost that the kill went: {shown}");
        assert_ne!(label.as_deref(), Some("not started"), "{shown}");
        assert!(
            shown.contains("told to end") && !shown.contains("still run"),
            "{shown}"
        );
    });
}

/// `^a x` on a tab whose restart's kill went, its end unseen: it asks
/// nothing, closes the tab, starts nothing, says nothing of the program
/// running, and leaves the program as it was (#1792).
#[test]
fn x_on_a_tab_whose_kill_went_unseen_closes_it_saying_nothing_runs() {
    let dir = short_dir();
    let jar = pausing_at(dir.path(), "signal-looked");
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), jar, crate::pane::jar::place::HOLD);
        let (first, _) = told_and_outlived(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        app.close_active_tab();
        let asked = matches!(app.state.mode, Mode::Prompting(_));
        if asked {
            app.handle_key(key('y')).unwrap();
        }
        let flash = app.flash_text().unwrap_or_default().to_string();
        assert!(!asked, "^a x asked: {flash}");
        assert!(app.runtime.project().pane_tabs.is_none(), "the tab stayed");
        assert!(!flash.contains("still run"), "{flash}");
        assert_eq!(starts(dir.path()), vec![first], "a start");
        assert!(alive(first), "^a x ended the program it says nothing of");
    });
}

/// `^a x` on a live tab whose jar is stopped, held and silent: it asks,
/// closes the tab, starts nothing, and says nothing of the program running
/// (#1792).
#[test]
fn x_on_a_tab_whose_jar_is_held_and_silent_asks_and_closes_it() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let (first, _, jar) = hup_tab(&mut app, dir.path());
        let _ends = Ends(vec![first]);
        stop(jar);
        app.close_active_tab();
        let asked = matches!(app.state.mode, Mode::Prompting(_));
        if asked {
            app.handle_key(key('y')).unwrap();
        }
        let flash = app.flash_text().unwrap_or_default().to_string();
        let _ = rustix::process::kill_process(jar, rustix::process::Signal::CONT);
        assert!(asked, "^a x didn't ask on a live tab");
        assert!(app.runtime.project().pane_tabs.is_none(), "the tab stayed");
        assert!(!flash.contains("still run"), "{flash}");
        assert_eq!(starts(dir.path()), vec![first], "a start");
    });
}
