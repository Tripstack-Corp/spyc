//! S2c: jars no spyc owns, offered back at a spyc's start
//! (`app::orphan_jars`): restored, a pane comes back as a tab with the same
//! program, never started again; discarded, it ends with its program; a jar
//! this spyc holds is never offered, and the look is made once.

use super::jar_start::{
    built_jar, end, eventually, jar_app, jar_says, land, live_tab, short_dir, tabs,
};
use super::*;
use crate::fork_lock::Fork;
use std::path::Path;

/// A spyc's tab, left by a crash of that spyc: its jar and program run on,
/// the jar told what it holds. Its program's pid and its jar's socket.
fn left_by_a_crash(dir: &Path) -> (i32, std::path::PathBuf) {
    let mut first = jar_app(dir, built_jar(), crate::pane::jar::place::HOLD);
    let program = live_tab(&mut first, dir);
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
    (program, socket)
}

/// Look for jars no spyc owns, as the loop does once startup settles, and
/// land what it finds, through [`crate::patience`].
fn look(app: &mut App) {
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

fn offering(app: &App) -> bool {
    matches!(&app.state.mode, Mode::Prompting(p) if matches!(p.kind, PromptKind::OrphanJars))
}

fn asking_to_end(app: &App) -> bool {
    matches!(&app.state.mode, Mode::Prompting(p) if matches!(p.kind, PromptKind::OrphanJarsDiscard))
}

/// What is up now drawn, as the loop draws a frame.
fn drawn(app: &mut App) {
    let sent = app
        .runtime
        .inputs_read
        .load(std::sync::atomic::Ordering::SeqCst);
    app.note_frame_drawn(sent);
}

/// `c` typed now: read by the input reader, then taken by the loop.
fn typed(app: &mut App, c: char) {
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
    rustix::process::Pid::from_raw(pid)
        .is_some_and(|p| rustix::process::test_kill_process(p).is_ok())
}

/// Restored, a jar no spyc owns comes back as a tab, the same program,
/// taken back rather than started again.
#[test]
fn a_jar_no_spyc_owns_is_offered_and_restored_as_its_tab() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (program, socket) = left_by_a_crash(dir.path());
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        look(&mut app);
        assert!(offering(&app), "spyc offers the jar back");
        drawn(&mut app);
        typed(&mut app, 'x');
        assert!(offering(&app), "a stray key doesn't answer");
        typed(&mut app, 'r');
        assert!(!offering(&app));
        land(&mut app);
        assert!(tabs(&mut app).active().adopted(), "its jar was taken back");
        assert_eq!(tabs(&mut app).active().jar_socket(), Some(socket.as_path()));
        assert_eq!(
            tabs(&mut app).active().process_id(),
            u32::try_from(program).ok(),
            "the same program"
        );
        assert!(!app.settle_orphan_jars(), "the look is made once");
        end(&mut app);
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
        typed(&mut app, 'd');
        assert!(asking_to_end(&app), "`d` asks before it ends anything");
        assert!(running(program), "`d` alone ended the program");
        drawn(&mut app);
        typed(&mut app, 'Y');
        eventually("the jar and its program ended", || {
            !running(program) && !socket.exists()
        });
    });
}

/// Run `fx` as the loop's executor does.
fn run(app: &mut App, fx: Vec<Effect>) {
    use ratatui::backend::CrosstermBackend;
    use ratatui::layout::Rect;
    use ratatui::{Terminal, TerminalOptions, Viewport};
    let mut terminal = Terminal::with_options(
        CrosstermBackend::new(std::io::stdout()),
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

/// C13: the answer that ends jars no spyc owns is work for the executor, an
/// effect, never OS work in the key handler.
#[test]
fn ending_jars_no_spyc_owns_is_an_effect() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (program, socket) = left_by_a_crash(dir.path());
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        look(&mut app);
        drawn(&mut app);
        typed(&mut app, 'd');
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

/// C11: a discard that fails says why: here the jar's token has gone, so
/// this spyc can't end it, and the jar runs on.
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
        typed(&mut app, 'd');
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
        rustix::process::kill_process_group(
            rustix::process::Pid::from_raw(program).unwrap(),
            rustix::process::Signal::KILL,
        )
        .ok();
    });
}

/// C11: a discard whose jar has gone meanwhile (its program ended while
/// the user read the pop-up) says so, never that it still runs: the
/// connect's failure is no evidence it does.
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
        typed(&mut app, 'd');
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
        typed(&mut app, 'd');
        assert!(asking_to_end(&app));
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
        typed(&mut app, 'd');
        assert!(asking_to_end(&app), "premise: `d` asks");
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

/// The refuter's finding on the orphan fix: ordinary typing at a normal pace,
/// one key after each frame, into what looks like the session never ends a
/// program. `body` has a `d` and then a `y`, and caps lock gives `BODY`.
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
                typed(&mut app, c);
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
    let written = at("EndSynchronizedUpdate)");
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
    use crate::pane::jar::orphans::Orphan;
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        let orphan = |name: &str, held_by| Orphan {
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
            held_by,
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
        typed(&mut app, 'd');
        assert!(asking_to_end(&app));
        assert!(!asked(&app).contains("kept"), "asked to end a held jar");
        drawn(&mut app);
        typed(&mut app, 'n');
        assert!(asking_again(&app, &asked), "the offer wasn't asked again");
        drawn(&mut app);
        typed(&mut app, 'd');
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
    });
}

/// The offer is up again, naming the held jar.
fn asking_again(app: &App, asked: &impl Fn(&App) -> String) -> bool {
    offering(app) && asked(app).contains("held by spyc 4242")
}
