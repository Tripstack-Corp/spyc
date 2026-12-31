//! Jars no spyc owns, offered back at a spyc's start (`app::orphan_jars`):
//! restored, a pane comes back as a tab with the same program, never started
//! again; discarded, it ends with its program; a jar this spyc holds is never
//! offered, and the look is made once.

use super::jar_start::{
    built_jar, end, eventually, jar_app, jar_says, land, live_tab, short_dir, shows, tabs,
};
use super::*;
use crate::fork_lock::Fork;
use std::path::Path;

#[path = "jar_orphans_again.rs"]
mod again;

/// A spyc's tab, left by a crash of that spyc: its jar and program run on,
/// the jar told what it holds. Its program's pid and its jar's socket.
fn left_by_a_crash(dir: &Path) -> (i32, std::path::PathBuf) {
    let mut first = jar_app(dir, built_jar(), crate::pane::jar::place::HOLD);
    let program = live_tab(&mut first, dir);
    (program, crash(first))
}

/// A tab running `program` in `dir`, left by a crash of its spyc as
/// [`left_by_a_crash`] leaves one: its jar's socket.
fn tab_left_by_a_crash(dir: &Path, program: &str) -> std::path::PathBuf {
    let mut first = jar_app(dir, built_jar(), crate::pane::jar::place::HOLD);
    assert!(first.open_pane_tab_in(program, dir));
    land(&mut first);
    crash(first)
}

/// `first` crashes, its tab's jar and program running on, the jar told what
/// it holds: that jar's socket.
pub(super) fn crash(mut first: App) -> std::path::PathBuf {
    let socket = tabs(&mut first)
        .active()
        .jar_socket()
        .unwrap()
        .to_path_buf();
    let home = first.state.active_project().anchor().display().to_string();
    first.settle_jar_info();
    eventually("the jar knows its tab", || {
        jar_says(&socket, "project_home").as_deref() == Some(home.as_str())
    });
    let crashed = first.runtime.project_mut().pane_tabs.take().unwrap();
    crashed.active().host.sever_jar();
    std::mem::forget(crashed);
    std::mem::forget(first);
    // The jar hears its owner went in its own time, and until then names it:
    // a look before that finds the jar held, not one no spyc owns (#1467).
    eventually("the jar hears its owner go", || {
        jar_says(&socket, "owner").is_some_and(|o| o.starts_with("none"))
    });
    socket
}

/// Look for jars no spyc owns, as the loop does once startup settles, and
/// land what it finds, through [`crate::patience`].
pub(super) fn look(app: &mut App) {
    assert!(app.settle_orphan_jars(), "the look starts");
    let mut patience = crate::patience::Patience::new("the look to land");
    while !app
        .runtime
        .orphan_results
        .wait(std::time::Duration::from_millis(50))
    {
        patience.tick(|| "no look has landed".to_string());
    }
    app.apply_orphan_jars();
}

pub(super) fn offering(app: &App) -> bool {
    matches!(&app.state.mode, Mode::Prompting(p) if matches!(p.kind, PromptKind::OrphanJars))
}

fn asking_to_end(app: &App) -> bool {
    matches!(&app.state.mode, Mode::Prompting(p) if matches!(p.kind, PromptKind::OrphanJarsDiscard { .. }))
}

/// A jar no spyc owns named `name`, as a look reports it, its program
/// `ended` or still running; nothing answers at its socket in `dir`.
fn reported(dir: &Path, name: &str, ended: bool) -> crate::pane::jar::orphans::Orphan {
    crate::pane::jar::orphans::Orphan {
        socket: dir.join(format!("{name}.sock")),
        is: "pane".into(),
        label: name.into(),
        command: "make".into(),
        program: String::new(),
        agent: String::new(),
        project: String::new(),
        project_home: String::new(),
        pane_id: String::new(),
        cwd: String::new(),
        cwd_gone: false,
        ended,
        held_by: None,
        holder_answered: false,
        session: String::new(),
    }
}

/// `r` typed at the offer, and answered once each offered jar has been asked
/// again.
pub(super) fn takes_the_offer(app: &mut App) {
    typed(app, 'r');
    eventually("`r` is answered", || {
        app.apply_orphan_jars();
        !offering(app)
    });
}

/// `d` typed at the offer, and its question up once each offered jar has
/// been asked again.
fn asks_to_discard(app: &mut App) {
    typed(app, 'd');
    eventually("`d` asks", || {
        app.apply_orphan_jars();
        asking_to_end(app)
    });
}

/// `found` offered, as a look lands it, and `d` typed there.
fn asked_to_discard(app: &mut App, found: Vec<crate::pane::jar::orphans::Orphan>) {
    app.runtime.orphan_results.land(found);
    assert!(app.apply_orphan_jars());
    assert!(offering(app), "nothing offered");
    drawn(app);
    asks_to_discard(app);
}

/// `n` at the question, back to the offer, then `Esc` there.
fn leave(app: &mut App) {
    drawn(app);
    typed(app, 'n');
    drawn(app);
    app.runtime
        .inputs_read
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    app.runtime.inputs_handled += 1;
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
        .unwrap();
    assert!(!offering(app), "premise: `Esc` leaves them");
}

/// The frame drawn now, a row a line.
fn on_screen(app: &mut App) -> String {
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 32)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    let buf = terminal.backend().buffer().clone();
    (0..buf.area.height)
        .map(|y| {
            (0..buf.area.width)
                .map(|x| buf.cell((x, y)).map_or(" ", |c| c.symbol()))
                .collect::<String>()
                + "\n"
        })
        .collect()
}

/// What is up now drawn, as the loop draws a frame.
pub(super) fn drawn(app: &mut App) {
    let sent = app
        .runtime
        .inputs_read
        .load(std::sync::atomic::Ordering::SeqCst);
    app.note_frame_drawn(sent);
}

/// `c` typed now: read by the input reader, then taken by the loop.
pub(super) fn typed(app: &mut App, c: char) {
    app.runtime
        .inputs_read
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    taken(app, c);
}

/// `c`, read by the input reader earlier, taken by the loop now, and what
/// it asks for run as the loop's executor runs it.
fn taken(app: &mut App, c: char) {
    app.runtime.inputs_handled += 1;
    let fx = app.handle_key(key(c)).unwrap();
    run(app, fx);
}

fn running(pid: i32) -> bool {
    crate::running::runs(pid)
}

/// Restored, a jar no spyc owns comes back as a tab, the same program,
/// taken back rather than started again.
#[test]
fn a_jar_no_spyc_owns_is_offered_and_restored_as_its_tab() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (program, socket) = left_by_a_crash(dir.path());
        let id = jar_says(&socket, "pane_id").filter(|id| !id.is_empty());
        let id = id.expect("premise: the jar names its pane");
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        look(&mut app);
        assert!(offering(&app), "spyc offers the jar back");
        drawn(&mut app);
        typed(&mut app, 'x');
        assert!(offering(&app), "a stray key doesn't answer");
        takes_the_offer(&mut app);
        land(&mut app);
        assert!(tabs(&mut app).active().adopted(), "its jar was taken back");
        assert_eq!(tabs(&mut app).active().jar_socket(), Some(socket.as_path()));
        assert_eq!(
            tabs(&mut app).active().process_id(),
            u32::try_from(program).ok(),
            "the same program"
        );
        assert_eq!(
            tabs(&mut app).active_info().id,
            id,
            "the tab has another pane id than its program was given"
        );
        assert!(!app.settle_orphan_jars(), "the look is made once");
        end(&mut app);
    });
}

/// A spyc whose one tab has the id that a crashed spyc's jar was told, as a
/// tab refused at a restore has beside its own jar, once `r` has taken the
/// offer of that jar: the spyc, its tab's program and the jar's.
fn offer_taken_beside_a_tab_of_its_id(dir: &Path) -> (App, [Option<u32>; 2]) {
    let (program, socket) = left_by_a_crash(dir);
    let id = jar_says(&socket, "pane_id").filter(|id| !id.is_empty());
    let mut app = jar_app(dir, built_jar(), crate::pane::jar::place::HOLD);
    let elsewhere = dir.join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    let other = live_tab(&mut app, &elsewhere);
    tabs(&mut app).tabs_mut()[0].info.id = id.expect("premise: the jar names its pane");
    look(&mut app);
    assert!(offering(&app), "spyc offers the jar back");
    drawn(&mut app);
    takes_the_offer(&mut app);
    (app, [other, program].map(|p| u32::try_from(p).ok()))
}

/// The programs of `app`'s tabs.
fn programs(app: &mut App) -> Vec<Option<u32>> {
    let tabs = tabs(app).tabs().iter();
    tabs.map(|e| e.pane.process_id()).collect()
}

/// An offered jar comes back as a tab with an id of its own where a tab here
/// has the one it was told.
#[test]
fn an_offered_jar_takes_no_id_a_tab_here_has() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (mut app, before) = offer_taken_beside_a_tab_of_its_id(dir.path());
        land(&mut app);
        let ids: Vec<String> = (tabs(&mut app).tabs().iter())
            .map(|e| e.info.id.clone())
            .collect();
        assert_eq!(ids.len(), 2, "{ids:?}");
        assert_ne!(ids[0], ids[1], "two tabs have one id");
        assert_eq!(programs(&mut app), before, "each tab has its program");
        end(&mut app);
    });
}

/// A start lands in its own tab, whatever tab before it has its id: the
/// program it brings is never ended as a closed tab's.
#[test]
fn a_start_lands_in_its_own_tab_beside_another_of_its_id() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (mut app, before) = offer_taken_beside_a_tab_of_its_id(dir.path());
        let id = tabs(&mut app).tabs()[1].info.id.clone();
        tabs(&mut app).tabs_mut()[0].info.id = id;
        land(&mut app);
        assert_eq!(programs(&mut app), before, "each tab has its program");
        end(&mut app);
    });
}

/// How the program of a jar no spyc owns ends.
#[derive(Clone, Copy)]
enum Ends {
    /// By itself, with this code.
    Exits(i32),
    /// By this signal.
    By(rustix::process::Signal),
}

/// #2131: a jar whose program ended with no spyc there is restored as a tab
/// showing the program's last screen and how it exited, `shown`. Its exit is
/// collected once, as a live tab's is, so its jar ends, and `^a R` there
/// starts the program again.
fn restored_showing_its_end(ends: Ends, shown: &str) {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (starts, fifo) = (dir.path().join("starts"), dir.path().join("fifo"));
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&fifo)
                .fork_status()
                .unwrap()
                .success()
        );
        let code = match ends {
            Ends::Exits(code) => code,
            Ends::By(_) => 0,
        };
        let program = format!(
            "sh -c 'echo said hello; echo $$ >> {}; read line < {}; echo \"said $line\"; exit {code}'",
            starts.display(),
            fifo.display()
        );
        let socket = tab_left_by_a_crash(dir.path(), &program);
        let started = || std::fs::read_to_string(&starts).map_or(0, |s| s.lines().count());
        eventually("its program started", || started() == 1);
        // The program ends with no spyc there; its jar keeps the exit.
        let (said, told) = match ends {
            Ends::Exits(_) => (
                "said goodbye",
                Some(std::thread::spawn(move || {
                    std::fs::write(fifo, "goodbye\n")
                })),
            ),
            Ends::By(signal) => {
                let pid = std::fs::read_to_string(&starts).unwrap();
                let pid = rustix::process::Pid::from_raw(pid.trim().parse().unwrap()).unwrap();
                rustix::process::kill_process(pid, signal).unwrap();
                ("said hello", None)
            }
        };
        eventually("its jar keeps its program's exit", || {
            jar_says(&socket, "exit").is_some()
        });
        if let Some(told) = told {
            told.join().unwrap().unwrap();
        }

        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        look(&mut app);
        assert!(offering(&app), "spyc offers the jar back");
        drawn(&mut app);
        takes_the_offer(&mut app);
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
            label.ends_with(shown),
            "the tab doesn't say how its program exited: {label}"
        );
        shows(&mut app, said);
        // A jar's socket goes before its process ends (`spyc-jar`'s `end`),
        // and `^a R` refuses to start a program beside a jar whose process
        // still runs: the jar has ended once both have gone (#2170).
        eventually("its jar ends once its exit is collected", || {
            let pane = tabs(&mut app).active();
            let process = pane.host.jar_facts().process;
            !socket.exists() && crate::pane::jar::held(pane.jar_socket(), process).is_none()
        });
        assert_eq!(started(), 1, "restoring it started the program again");

        app.restart_active_tab();
        assert!(
            !matches!(&app.state.mode, Mode::Prompting(_)),
            "`^a R` asks first on a tab whose program has ended"
        );
        eventually("`^a R` starts the program again", || {
            app.apply_pane_starts();
            started() == 2
        });
        end(&mut app);
    });
}

#[test]
fn a_jar_whose_program_ended_is_restored_as_a_tab_showing_its_end() {
    restored_showing_its_end(Ends::Exits(3), "[exited 3]");
}

/// #2131 with #2480: so is one whose program was killed, by hand or by the
/// kernel. Only a session's restore starts a program ended by the signals a
/// quit sends.
#[test]
fn a_jar_whose_program_was_killed_is_restored_as_a_tab_showing_its_end() {
    use rustix::process::Signal;
    restored_showing_its_end(Ends::By(Signal::KILL), "[exited signal 9]");
}

#[test]
fn a_jar_whose_program_was_terminated_is_restored_as_a_tab_showing_its_end() {
    use rustix::process::Signal;
    restored_showing_its_end(Ends::By(Signal::TERM), "[exited signal 15]");
}

/// #2131: the question whether to end the programs of jars no spyc owns
/// counts only those still running, and names a jar whose program has ended
/// apart, as ended: it holds nothing to end. Discarded, that jar goes too.
#[test]
fn the_question_to_end_them_counts_only_programs_still_running() {
    use crate::pane::jar::orphans::Orphan;
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let orphan = |name: &str, ended| reported(dir.path(), name, ended);
        let asked = |app: &App| {
            if let Mode::Prompting(p) = &app.state.mode {
                p.prefix.clone()
            } else {
                String::new()
            }
        };
        let ask_to_end = |app: &mut App, found: Vec<Orphan>| {
            asked_to_discard(app, found);
            asked(app)
        };

        let yes = |app: &mut App| {
            drawn(app);
            app.runtime
                .inputs_read
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            app.runtime.inputs_handled += 1;
            let fx = app.handle_key(key('Y')).unwrap();
            (fx, app.flash_text().unwrap_or_default().to_string())
        };

        let running = ask_to_end(&mut app, vec![orphan("build", false)]);
        assert!(
            running.starts_with("End 1 program(s) no spyc owns: build"),
            "{running}"
        );
        assert!(!running.contains("ended"), "{running}");
        leave(&mut app);
        assert_eq!(
            app.flash_text().unwrap_or_default(),
            "jars: left running (spyc --jars lists them)"
        );

        let mixed = ask_to_end(&mut app, vec![orphan("build", false), orphan("test", true)]);
        assert!(
            mixed.starts_with("End 1 program(s) no spyc owns: build"),
            "an ended program is counted among those to end: {mixed}"
        );
        assert!(
            !mixed.contains("build, test"),
            "an ended program is named among those to end: {mixed}"
        );
        assert!(
            mixed.contains(" The jar whose program has ended goes too: test."),
            "the ended one isn't named as ended, in words for one: {mixed}"
        );
        let (_, said) = yes(&mut app);
        assert!(
            said.starts_with("jars: ending 1 program(s) no spyc owned"),
            "`Y` counts what the question didn't: {said}"
        );

        let two = ask_to_end(
            &mut app,
            vec![
                orphan("build", false),
                orphan("test", true),
                orphan("lint", true),
            ],
        );
        assert!(
            two.contains(" The 2 jars whose programs have ended go too: test, lint."),
            "{two}"
        );
        leave(&mut app);
        assert_eq!(
            app.flash_text().unwrap_or_default(),
            "jars: left as they are (spyc --jars lists them)",
            "`Esc` says only that a program still runs"
        );

        let ended = ask_to_end(&mut app, vec![orphan("test", true)]);
        assert!(
            !ended.contains("End "),
            "asked to end a program that has ended: {ended}"
        );
        assert!(
            ended.starts_with("Discard the jar no spyc owns whose program has ended: test?"),
            "{ended}"
        );
        leave(&mut app);
        let left = app.flash_text().unwrap_or_default().to_string();
        assert!(
            left.starts_with("jars: ") && !left.contains("running"),
            "`Esc` says a program that has ended runs: {left}"
        );

        ask_to_end(&mut app, vec![orphan("test", true), orphan("lint", true)]);
        let (_, said) = yes(&mut app);
        assert_eq!(
            said, "jars: discarding the 2 jars no spyc owned whose programs had ended",
            "`Y` doesn't count the jars it discards, in words for several"
        );

        ask_to_end(&mut app, vec![orphan("test", true)]);
        let (fx, said) = yes(&mut app);
        let gone = [dir.path().join("test.sock")];
        assert!(
            matches!(fx.as_slice(), [Effect::DiscardOrphanJars { sockets }] if *sockets == gone),
            "the ended program's jar isn't discarded: {fx:?}"
        );
        assert!(
            said.starts_with("jars: discarding the jar") && !said.contains("ending"),
            "`Y` says it ends a program that has ended: {said}"
        );
    });
}

/// The offer seen on the last terminal takes no key typed before the next one
/// has shown it (#2617).
#[test]
fn the_offer_is_answered_once_a_new_terminal_shows_it() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.runtime
            .orphan_results
            .land(vec![reported(dir.path(), "test", false)]);
        assert!(app.apply_orphan_jars());
        assert!(offering(&app), "nothing offered");
        drawn(&mut app);
        app.hold_question_for_new_terminal();
        typed(&mut app, 'r');
        assert!(
            offering(&app) && !app.apply_orphan_jars(),
            "a key typed early answered the offer"
        );
        drawn(&mut app);
        takes_the_offer(&mut app);
    });
}

/// Discarded, a jar no spyc owns ends, and its program with it: `d` asks
/// first, and `y` there ends them.
#[test]
fn a_discarded_jar_no_spyc_owns_ends_with_its_program() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (program, socket) = left_by_a_crash(dir.path());
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        look(&mut app);
        assert!(offering(&app));
        drawn(&mut app);
        asks_to_discard(&mut app);
        assert!(running(program), "`d` alone ended the program");
        drawn(&mut app);
        typed(&mut app, 'Y');
        eventually("the jar and its program ended", || {
            !running(program) && !socket.exists()
        });
    });
}

/// Run `fx` as the loop's executor does.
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
    let fg = crate::app::ForegroundExec {
        park: std::sync::Arc::default(),
        acked: std::sync::Arc::default(),
        reader_done: std::sync::Arc::default(),
        reader: std::thread::current(),
    };
    app.run_effects(fx, &mut terminal, &fg);
}

/// The answer that ends jars no spyc owns is work for the executor, an
/// effect, never OS work in the key handler.
#[test]
fn ending_jars_no_spyc_owns_is_an_effect() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (program, socket) = left_by_a_crash(dir.path());
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        look(&mut app);
        drawn(&mut app);
        asks_to_discard(&mut app);
        drawn(&mut app);
        app.runtime
            .inputs_read
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        app.runtime.inputs_handled += 1;
        let fx = app.handle_key(key('Y')).unwrap();
        assert!(
            matches!(fx.as_slice(), [Effect::DiscardOrphanJars { sockets }] if sockets == std::slice::from_ref(&socket)),
            "the handler ended the jars itself"
        );
        assert!(running(program), "nothing ended before the executor ran");
        run(&mut app, fx);
        eventually("the jar and its program ended", || {
            !running(program) && !socket.exists()
        });
    });
}

/// A discard that fails says why: here the jar's token has gone, so this spyc
/// can't end it, and the jar runs on.
#[test]
fn a_discard_that_fails_says_why() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (program, socket) = left_by_a_crash(dir.path());
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        look(&mut app);
        let tokens = dir.path().join("tokens");
        std::fs::remove_file(tokens.join(socket.file_stem().unwrap())).unwrap();
        drawn(&mut app);
        asks_to_discard(&mut app);
        drawn(&mut app);
        app.runtime
            .inputs_read
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        app.runtime.inputs_handled += 1;
        let fx = app.handle_key(key('Y')).unwrap();
        run(&mut app, fx);
        eventually("the discard's failure is said", || {
            app.apply_orphan_jars();
            app.flash_text().is_some_and(|f| f.contains("no token"))
        });
        assert!(running(program), "premise: the jar's program runs on");
        let said = app.flash_text().unwrap_or_default().to_string();
        assert!(
            said.contains("still runs"),
            "a live jar's failed discard: {said}"
        );
        let _ = crate::pane::jar::orphans::discard(app.runtime.jar_place.clone(), &socket);
        crate::test_jars::signal_program(
            rustix::process::Pid::from_raw(program).unwrap(),
            rustix::process::Signal::KILL,
        );
    });
}

/// A discard whose jar has gone meanwhile (its program ended while the user
/// read the pop-up) says so, never that it still runs: the connect's failure
/// is no evidence it does.
#[test]
fn a_discard_of_a_jar_already_gone_never_says_it_still_runs() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (program, socket) = left_by_a_crash(dir.path());
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        look(&mut app);
        crate::pane::jar::orphans::discard(app.runtime.jar_place.clone(), &socket)
            .expect("premise: the jar ends");
        eventually("the jar and its program ended", || {
            !running(program) && !socket.exists()
        });
        drawn(&mut app);
        asks_to_discard(&mut app);
        drawn(&mut app);
        app.runtime
            .inputs_read
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        app.runtime.inputs_handled += 1;
        let fx = app.handle_key(key('Y')).unwrap();
        run(&mut app, fx);
        eventually("the discard's outcome is said", || {
            app.apply_orphan_jars();
            app.flash_text().is_some_and(|f| f.contains("gone"))
        });
        let said = app.flash_text().unwrap_or_default().to_string();
        assert!(
            !said.contains("still run"),
            "a gone jar said to run: {said}"
        );
    });
}

/// Keys the reader read before a pop-up about jars no spyc owns was drawn
/// answer nothing, the offer's or the question whether to end them; any key
/// but `y` at that question goes back to the offer.
#[test]
fn keys_read_before_a_pop_up_was_drawn_answer_nothing() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (program, socket) = left_by_a_crash(dir.path());
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        look(&mut app);
        // `d`, `d`, `Y` read while the offer was being put up.
        app.runtime
            .inputs_read
            .fetch_add(3, std::sync::atomic::Ordering::SeqCst);
        drawn(&mut app);
        for c in ['d', 'd', 'Y'] {
            taken(&mut app, c);
        }
        assert!(offering(&app), "keys typed before the offer answered it");
        asks_to_discard(&mut app);
        // `Y` read before the question was drawn.
        app.runtime
            .inputs_read
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        drawn(&mut app);
        taken(&mut app, 'Y');
        assert!(
            asking_to_end(&app),
            "a key typed before the question answered it"
        );
        typed(&mut app, 'u');
        assert!(offering(&app), "anything but `Y` goes back to the offer");
        assert!(running(program), "the program was ended");
        let _ = crate::pane::jar::orphans::discard(app.runtime.jar_place.clone(), &socket);
    });
}

/// A key that reached spyc before the offer was ever drawn answers nothing:
/// typed for whatever the screen showed then, a `d` would end every program
/// the offer names.
#[test]
fn a_key_before_the_offer_is_drawn_doesnt_answer_it() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (program, socket) = left_by_a_crash(dir.path());
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        look(&mut app);
        assert!(offering(&app), "spyc offers the jar back");
        app.handle_key(key('d')).unwrap();
        let answered = !offering(&app);
        let ran = running(program);
        // The jar no spyc owns, ended by the test once it has looked.
        let _ = crate::pane::jar::orphans::discard(app.runtime.jar_place.clone(), &socket);
        assert!(
            !answered,
            "a key typed before the offer appeared answered it"
        );
        assert!(ran, "its program was ended");
    });
}

/// `^d` and `^r` at the offer are no answer (#1421): a pop-up's letters
/// answer only with no modifier held, so the detach key met on this pop-up
/// neither asks to end the programs nor takes them back, and a chorded `Y`
/// at the question whether to end them ends nothing.
#[test]
fn a_chorded_letter_answers_no_pop_up_about_jars_no_spyc_owns() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (program, socket) = left_by_a_crash(dir.path());
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        look(&mut app);
        assert!(offering(&app), "spyc offers the jar back");
        let chord = |app: &mut App, c: char, modifiers: KeyModifiers| {
            drawn(app);
            app.runtime
                .inputs_read
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            app.runtime.inputs_handled += 1;
            app.handle_key(KeyEvent::new(KeyCode::Char(c), modifiers))
                .unwrap();
        };
        let mut said = Vec::new();
        for (c, modifiers) in [
            ('d', KeyModifiers::CONTROL),
            ('d', KeyModifiers::ALT),
            ('r', KeyModifiers::CONTROL),
        ] {
            chord(&mut app, c, modifiers);
            if !offering(&app) {
                said.push(format!("{modifiers:?}+{c} answered the offer"));
                app.state.mode = Mode::Normal;
                app.offer_orphan_jars();
            }
        }
        if !said.is_empty() {
            let _ = crate::pane::jar::orphans::discard(app.runtime.jar_place.clone(), &socket);
            if app.runtime.project_mut().pane_tabs.is_some() {
                land(&mut app);
                end(&mut app);
            }
            panic!("{said:?}");
        }
        drawn(&mut app);
        asks_to_discard(&mut app);
        chord(&mut app, 'Y', KeyModifiers::CONTROL | KeyModifiers::SHIFT);
        let ran = running(program);
        let _ = crate::pane::jar::orphans::discard(app.runtime.jar_place.clone(), &socket);
        assert!(ran, "a chorded `Y` ended the program no spyc owned");
    });
}

/// A jar this spyc holds is never offered.
#[test]
fn a_jar_this_spyc_holds_is_not_offered() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        live_tab(&mut app, dir.path());
        look(&mut app);
        assert!(!offering(&app), "an owned jar was offered");
        end(&mut app);
    });
}

/// Ordinary typing at a normal pace, one key after each frame, into what
/// looks like the session never ends a program. `body` has a `d` and then a
/// `y`, and caps lock gives `BODY`.
#[test]
fn typing_a_word_at_the_offer_ends_nothing() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (program, socket) = left_by_a_crash(dir.path());
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        look(&mut app);
        assert!(offering(&app));
        for word in ["body", " nobody", " tidy", " BODY"] {
            for c in word.chars() {
                drawn(&mut app);
                if c == 'd' {
                    asks_to_discard(&mut app);
                } else {
                    typed(&mut app, c);
                }
            }
            if !offering(&app) {
                // Answered: end what the answer left running, then fail.
                let _ = crate::pane::jar::orphans::discard(app.runtime.jar_place.clone(), &socket);
                panic!("typing {word:?} answered the offer");
            }
        }
        let ran = running(program);
        let _ = crate::pane::jar::orphans::discard(app.runtime.jar_place.clone(), &socket);
        assert!(ran, "typing ended the program no spyc owned");
    });
}

/// The orphan pop-ups' answer is read against the reader's count taken once
/// the frame that first shows them is on the terminal: a key read while that
/// frame was built and written was typed before the pop-up was on the screen.
/// `render_frame` is driven by no harness, so its source is read.
#[test]
fn a_pop_up_counts_keys_from_after_its_frame_is_written() {
    let production = crate::guard_support::production_half(include_str!("../run.rs"));
    let body = production
        .split_once("fn render_frame(")
        .expect("render_frame exists")
        .1
        .split_once("\n    }\n")
        .expect("render_frame ends")
        .0;
    let at = |needle: &str| {
        body.find(needle)
            .unwrap_or_else(|| panic!("render_frame names {needle}"))
    };
    let written = at("Write::flush(terminal");
    let counted = at("inputs_read");
    let noted = at("note_frame_drawn(");
    assert!(
        written < counted && counted < noted,
        "the reader's count is read before the frame is written"
    );
}

/// #1875: what `spyc attach` says as its session's spyc crashes, read as it
/// reads it (`ended_hint_in`): `spyc -r` for a saved session whose jar runs
/// on, but never one a spyc runs, and never for a jar whose token this spyc
/// doesn't keep, which `spyc -r` couldn't take back.
#[test]
fn a_crashed_sessions_hint_needs_no_spyc_running_it_and_its_jars_token() {
    use crate::pane::jar::attach::ended_hint_in;
    use crate::state::sessions::{Manifest, SavedTask};
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (program, socket) = left_by_a_crash(dir.path());
        // Its token, kept where a spyc of this user's keeps tokens, as
        // `spyc attach` reads them: the test's jar place keeps its own.
        let kept = crate::state::state_root()
            .expect("a state root")
            .join("jar-tokens");
        std::fs::create_dir_all(&kept).unwrap();
        for token in std::fs::read_dir(dir.path().join("tokens"))
            .unwrap()
            .flatten()
        {
            std::fs::copy(token.path(), kept.join(token.file_name())).unwrap();
        }
        let mut saved = Manifest::one_project(1, 0, "ANISE", dir.path(), Vec::new());
        saved.tasks.push(SavedTask {
            title: "t".into(),
            cmd_display: "t".into(),
            jar_socket: socket.clone(),
        });
        let hint = |m: &Manifest| ended_hint_in(std::slice::from_ref(m), "ANISE");
        assert!(
            hint(&saved).is_some_and(|h| h.contains("`spyc -r`")),
            "premise: a crashed session whose jar runs on is named: {:?}",
            hint(&saved)
        );
        let mut other = std::process::Command::new("sleep")
            .arg("60")
            .fork_spawn()
            .expect("a process to stand for a spyc that runs the session");
        let mut running = saved.clone();
        running.pid = Some(other.id());
        running.process_started = crate::proc_group::started_epoch_secs(other.id());
        let named = hint(&running);
        let _ = other.kill();
        let _ = other.wait();
        assert_eq!(named, None, "a session a spyc runs is named");
        crate::pane::jar::session::forget_token(&socket);
        assert_eq!(
            hint(&saved),
            None,
            "a jar whose token isn't kept is counted"
        );
        if let Some(pid) = rustix::process::Pid::from_raw(program) {
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
        }
    });
}

/// #1793: a jar a running spyc that isn't answering holds is named in the
/// offer, by that spyc, and is neither ended nor taken back with the rest.
#[test]
fn a_jar_a_stopped_spyc_holds_is_named_and_never_ended() {
    use crate::pane::jar::orphans::{Lister, Orphan};
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let orphan = |name: &str, held_by: Option<u32>| Orphan {
            socket: dir.path().join(format!("{name}.sock")),
            is: "pane".into(),
            label: name.into(),
            command: "cat".into(),
            program: String::new(),
            agent: String::new(),
            project: String::new(),
            project_home: String::new(),
            pane_id: String::new(),
            cwd: String::new(),
            cwd_gone: false,
            ended: false,
            held_by: held_by.map(Lister::Here),
            holder_answered: false,
            session: String::new(),
        };
        let asked = |app: &App| {
            if let Mode::Prompting(p) = &app.state.mode {
                p.prefix.clone()
            } else {
                String::new()
            }
        };
        app.runtime
            .orphan_results
            .land(vec![orphan("free", None), orphan("kept", Some(4242))]);
        assert!(app.apply_orphan_jars());
        assert!(offering(&app), "nothing offered");
        let offer = asked(&app);
        assert!(
            offer.contains("kept, held by spyc 4242, not answering"),
            "{offer}"
        );
        drawn(&mut app);
        asks_to_discard(&mut app);
        assert!(!asked(&app).contains("kept"), "asked to end a held jar");
        drawn(&mut app);
        typed(&mut app, 'n');
        assert!(asking_again(&app, &asked), "the offer wasn't asked again");
        drawn(&mut app);
        asks_to_discard(&mut app);
        drawn(&mut app);
        app.runtime
            .inputs_read
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        app.runtime.inputs_handled += 1;
        let fx = app.handle_key(key('Y')).unwrap();
        let free = std::slice::from_ref(&dir.path().join("free.sock")).to_vec();
        assert!(
            matches!(fx.as_slice(), [Effect::DiscardOrphanJars { sockets }] if *sockets == free),
            "ended other than the free jar: {fx:?}"
        );

        // Held alone, it is said in a flash, and nothing is offered.
        app.runtime
            .orphan_results
            .land(vec![orphan("kept", Some(4242))]);
        assert!(app.apply_orphan_jars());
        assert!(!offering(&app), "offered a held jar");
        let said = app.flash_text().unwrap_or_default();
        assert!(said.contains("held by spyc 4242, not answering"), "{said}");

        // One its spyc says it holds is named held by it, never as not
        // answering (#2037).
        let said_so = Orphan {
            holder_answered: true,
            ..orphan("said", Some(4243))
        };
        app.runtime.orphan_results.land(vec![said_so]);
        assert!(app.apply_orphan_jars());
        assert!(!offering(&app), "offered a held jar");
        let said = app.flash_text().unwrap_or_default();
        assert!(
            said.contains("held by spyc 4243, left to it: said"),
            "{said}"
        );
    });
}

/// The offer is up again, naming the held jar.
fn asking_again(app: &App, asked: &impl Fn(&App) -> String) -> bool {
    offering(app) && asked(app).contains("held by spyc 4242")
}

/// #2131: the question `d` asks when every program has ended, as drawn:
/// its frame, title and answers, offers to end nothing, and its title says
/// what its text asks, of one jar or several.
#[test]
fn the_question_about_ended_jars_offers_to_end_nothing_on_screen() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        for (found, title) in [
            (
                vec![reported(dir.path(), "test", true)],
                "discard the jar? ",
            ),
            (
                vec![
                    reported(dir.path(), "test", true),
                    reported(dir.path(), "lint", true),
                ],
                "discard jars? ",
            ),
        ] {
            asked_to_discard(&mut app, found);
            let shown = on_screen(&mut app);
            assert!(
                shown.contains("┌ spyc — "),
                "premise: the question about the ended jar is drawn:\n{shown}"
            );
            assert!(
                !shown.contains("end their programs") && !shown.contains("ends them"),
                "the question about jars whose programs have ended offers to end them:\n{shown}"
            );
            assert!(
                shown.contains(&format!("┌ spyc — {title}"))
                    && shown.contains("[Y] shift-y discards"),
                "the title doesn't say what the question asks ({title}):\n{shown}"
            );
            leave(&mut app);
        }
    });
}

/// #2131: the question `d` asks while a program still runs, as drawn,
/// offers to end it, whether a jar whose program has ended is offered with
/// it or not.
#[test]
fn the_question_about_a_running_program_offers_to_end_it_on_screen() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        for found in [
            vec![reported(dir.path(), "build", false)],
            vec![
                reported(dir.path(), "build", false),
                reported(dir.path(), "test", true),
            ],
        ] {
            let jars = found.len();
            asked_to_discard(&mut app, found);
            let shown = on_screen(&mut app);
            assert!(
                shown.contains("┌ spyc — end their programs? ")
                    && shown.contains("[Y] shift-y ends them"),
                "the question to end a program still running ({jars} jar(s)) doesn't say so:\n{shown}"
            );
            assert!(
                !shown.contains("discard jars") && !shown.contains("shift-y discards"),
                "the question to end a program still running ({jars} jar(s)) asks only to discard:\n{shown}"
            );
            leave(&mut app);
        }
    });
}

/// `app` takes the jar at `socket`, which no spyc owns, back as a tab.
fn takes_back(app: &mut App, dir: &Path, socket: &Path) {
    let id = jar_says(socket, "pane_id").expect("the jar knows its tab");
    let saved = crate::state::sessions::elsewhere::tab("cat", dir, &id, socket);
    app.spawn_pane_tab(
        &saved.command,
        &saved.cwd,
        crate::app::pane_tabs::TabSlot::Append,
        None,
        Some(&saved),
        None,
    );
    land(app);
    assert!(
        tabs(app).active().adopted(),
        "premise: a spyc took the jar back as a tab"
    );
}

/// #2229: a jar found with no owner, and taken back as a tab of this spyc
/// while another prompt keeps the offer waiting, isn't offered once that
/// prompt closes.
#[test]
fn a_jar_taken_while_another_prompt_was_up_is_not_offered() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (program, socket) = left_by_a_crash(dir.path());
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        app.state.mode = Mode::Prompting(Prompt::simple(PromptKind::RemoveConfirm, "asked"));
        look(&mut app);
        assert!(!offering(&app), "premise: the offer waits on the prompt");
        takes_back(&mut app, dir.path(), &socket);
        app.state.mode = Mode::Normal;
        app.offer_orphan_jars();
        assert!(!offering(&app), "spyc offered the jar its own tab has");
        assert_eq!(
            tabs(&mut app).active().process_id(),
            u32::try_from(program).ok(),
            "the tab's program isn't the one it took back"
        );
        end(&mut app);
    });
}

/// #2149: a program that ends while the offer is up is counted as ended by
/// the question `d` asks, which offers to end nothing when no other runs.
#[test]
fn the_question_to_end_them_counts_a_program_that_ended_since_the_offer() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (program, socket) = left_by_a_crash(dir.path());
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        look(&mut app);
        assert!(offering(&app), "premise: the jar is offered");
        let pid = rustix::process::Pid::from_raw(program).expect("a pid");
        rustix::process::kill_process(pid, rustix::process::Signal::KILL).expect("its program");
        eventually("the jar keeps its program's exit", || {
            jar_says(&socket, "exit").is_some()
        });
        drawn(&mut app);
        asks_to_discard(&mut app);
        let Mode::Prompting(asked) = &app.state.mode else {
            unreachable!("asking to end them is a prompt");
        };
        assert!(
            matches!(
                asked.kind,
                PromptKind::OrphanJarsDiscard {
                    asks: crate::app::OrphanDiscard::Jar
                }
            ),
            "the question offers to end a program that has ended: {}",
            asked.prefix
        );
    });
}

/// #2149: a jar another spyc took while the offer was up is left out of what
/// `d` asks about; with none left, the offer closes, saying so, and the
/// program runs on in that spyc's tab.
#[test]
fn a_jar_taken_since_the_offer_is_not_asked_about() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (program, socket) = left_by_a_crash(dir.path());
        let [mut app, mut taker] =
            [(); 2].map(|()| jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD));
        look(&mut app);
        assert!(offering(&app), "premise: the jar is offered");
        takes_back(&mut taker, dir.path(), &socket);
        drawn(&mut app);
        typed(&mut app, 'd');
        eventually("`d` is answered", || {
            app.apply_orphan_jars();
            !offering(&app)
        });
        assert!(
            !asking_to_end(&app),
            "spyc asks to end the program of another spyc's tab"
        );
        let said = app.flash_text().unwrap_or_default();
        assert!(
            said.contains("none left to discard"),
            "the offer closed and doesn't say why: {said:?}"
        );
        assert!(running(program), "the taker's program ended");
        end(&mut taker);
    });
}

/// #2497: `r` takes no jar back that another spyc took while the offer was up;
/// with none left, the offer closes, saying so.
#[test]
fn a_jar_taken_since_the_offer_is_not_taken_back() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (program, socket) = left_by_a_crash(dir.path());
        let [mut app, mut taker] =
            [(); 2].map(|()| jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD));
        look(&mut app);
        assert!(offering(&app), "premise: the jar is offered");
        takes_back(&mut taker, dir.path(), &socket);
        drawn(&mut app);
        takes_the_offer(&mut app);
        let said = app.flash_text().unwrap_or_default().to_owned();
        let tabs_here = app.runtime.project().pane_tabs.is_some();
        let ran = running(program);
        end(&mut taker);
        assert!(said.contains("none left to take back"), "{said:?}");
        assert!(!tabs_here, "a tab opened for another spyc's jar");
        assert!(ran, "the taker's program ended");
    });
}

/// #2497: a jar in a session saved on another machine is named by that machine,
/// never by a pid, which says nothing here; and it is left to it.
#[test]
fn a_jar_of_another_machines_session_is_named_by_that_machine() {
    use crate::state::sessions::elsewhere;
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (program, socket) = left_by_a_crash(dir.path());
        let id = jar_says(&socket, "pane_id").expect("the jar knows its tab");
        let saved = elsewhere::tab("cat", dir.path(), &id, &socket);
        elsewhere::save_with(1, "ELSEWHERE_TEST", dir.path(), vec![saved]);
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        look(&mut app);
        let offered = offering(&app);
        let said = app.flash_text().unwrap_or_default().to_owned();
        let ran = running(program);
        let _ = crate::pane::jar::orphans::discard(app.runtime.jar_place.clone(), &socket);
        assert!(!offered && ran, "premise: it is left to that session");
        assert!(
            said.contains(&format!("saved on {}, another machine", elsewhere::HOST))
                && !said.contains("held by spyc"),
            "{said:?}"
        );
    });
}

/// #2149: between `d` and its question the offer takes only `Esc`, which
/// leaves the jars as they are: answers that land after it ask nothing.
#[test]
fn while_the_offered_jars_are_asked_again_only_esc_answers() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (program, socket) = left_by_a_crash(dir.path());
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        look(&mut app);
        drawn(&mut app);
        for c in ['d', 'r', 'Y'] {
            typed(&mut app, c);
            assert!(
                offering(&app),
                "{c:?} answered before `d`'s question was up"
            );
        }
        app.runtime
            .inputs_read
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        app.runtime.inputs_handled += 1;
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
            .unwrap();
        assert!(!offering(&app), "`Esc` doesn't close the offer");
        eventually("the jars' answers land", || {
            app.runtime
                .orphan_jars
                .asks
                .wait(std::time::Duration::from_millis(50))
        });
        app.apply_orphan_jars();
        assert!(
            matches!(app.state.mode, Mode::Normal),
            "answers that landed after `Esc` asked a question"
        );
        let ran = running(program);
        let _ = crate::pane::jar::orphans::discard(app.runtime.jar_place.clone(), &socket);
        assert!(ran, "a key dropped or `Esc` ended the program");
    });
}
