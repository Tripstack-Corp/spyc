//! What changes between the offer, `r` and the take-back (#2497): a jar that
//! goes, one another spyc has by its saved session, one a handover gives, and
//! an `Esc`. A program is never started a second time, and never taken from
//! the spyc that has it.

use super::*;
use crate::state::sessions::elsewhere;

/// A program that adds its pid to `dir/pid` each time it starts, and that no
/// hangup ends: it outlives its jar.
fn outlives_its_jar(dir: &Path) -> String {
    let pids = dir.join("pid");
    format!(
        "sh -c 'trap \"\" HUP; echo $$ >> {}; exec tail -f /dev/null'",
        pids.display()
    )
}

fn starts(dir: &Path) -> Vec<i32> {
    let pids = std::fs::read_to_string(dir.join("pid")).unwrap_or_default();
    pids.lines().filter_map(|l| l.trim().parse().ok()).collect()
}

fn kill(pid: i32) {
    let pid = rustix::process::Pid::from_raw(pid).expect("a pid");
    let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
}

/// End the jar at `socket` alone, as an out-of-memory kill does.
fn end_the_jar(socket: &Path) {
    let jar = jar_says(socket, "pid").expect("the jar's pid");
    let jar: i32 = jar.parse().expect("a pid");
    kill(jar);
    eventually("the jar has gone", || !running(jar));
}

/// When the jar goes.
#[derive(Clone, Copy, PartialEq)]
enum Goes {
    BeforeTheKey,
    BeforeTheTakeBack,
}

/// `r` for a jar that has gone since the offer starts nothing: nobody saw
/// its program end, and here that runs on without its jar.
fn starts_nothing_in_its_place(goes: Goes) {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let socket = tab_left_by_a_crash(dir.path(), &outlives_its_jar(dir.path()));
        eventually("its program started", || starts(dir.path()).len() == 1);
        let first = starts(dir.path())[0];
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        look(&mut app);
        assert!(offering(&app), "premise: the jar is offered");
        drawn(&mut app);
        if goes == Goes::BeforeTheKey {
            end_the_jar(&socket);
        } else {
            let at = socket.clone();
            let ends = Box::new(move || end_the_jar(&at));
            let before = &crate::app::pane_starts::BEFORE_LAUNCH;
            (before.lock().unwrap()).push((socket.display().to_string(), ends));
        }
        takes_the_offer(&mut app);
        eventually("the take-back to end", || {
            app.apply_pane_starts();
            app.drain_pane_output();
            !tabs(&mut app).active().starting()
        });
        let ran_on = running(first);
        // A second program, had one started, says so once it runs.
        if tabs(&mut app).active().process_id().is_some() {
            eventually("the second program", || starts(dir.path()).len() > 1);
        }
        let started = starts(dir.path());
        for pid in &started {
            kill(*pid);
        }
        end(&mut app);
        assert!(ran_on, "premise: the program outlived its jar");
        assert_eq!(started, [first], "its program was started a second time");
    });
}

#[test]
fn r_starts_nothing_for_a_jar_gone_before_the_key() {
    starts_nothing_in_its_place(Goes::BeforeTheKey);
}

#[test]
fn r_starts_nothing_for_a_jar_gone_before_the_take_back() {
    starts_nothing_in_its_place(Goes::BeforeTheTakeBack);
}

/// Save a session that lists the jar at `socket`, of the running spyc `pid`,
/// or of none, as a handover saves the session it gives.
fn a_session_lists(dir: &Path, socket: &Path, pid: Option<u32>) {
    let id = jar_says(socket, "pane_id").expect("the jar knows its tab");
    let tab = elsewhere::tab("cat", dir, &id, socket);
    let path = elsewhere::save_here(7, "TAKEN_SINCE", dir, vec![tab]);
    let mut json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let fields = json.as_object_mut().unwrap();
    fields.remove("pid");
    fields.remove("process_started");
    if let Some(pid) = pid {
        fields.insert("pid".into(), pid.into());
        let started = crate::proc_group::started_epoch_secs(pid).expect("its start");
        fields.insert("process_started".into(), started.into());
    }
    std::fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();
}

/// `r` once `since` has happened to the jar offered, which has no owner
/// throughout: what spyc says, and whether it opened a tab.
fn r_after(since: impl FnOnce(&Path, &Path)) -> (String, bool) {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (program, socket) = left_by_a_crash(dir.path());
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        look(&mut app);
        assert!(offering(&app), "premise: the jar is offered");
        since(dir.path(), &socket);
        drawn(&mut app);
        takes_the_offer(&mut app);
        let said = app.flash_text().unwrap_or_default().to_owned();
        let opened = app.runtime.project().pane_tabs.is_some();
        let ran = running(program);
        if opened {
            land(&mut app);
            end(&mut app);
        } else {
            let place = app.runtime.jar_place.clone();
            let _ = crate::pane::jar::orphans::discard(place, &socket);
        }
        assert!(ran, "its program ended: {said:?}");
        (said, opened)
    })
}

/// A jar another spyc kept for a later restore after the offer went up has no
/// owner, and that spyc's session lists it (#2239).
#[test]
fn r_leaves_a_jar_another_spyc_kept_since_the_offer() {
    left_to_that_spyc(|dir, socket, pid| a_session_lists(dir, socket, Some(pid)));
}

/// A jar that a `spyc -r` elsewhere is taking back has that spyc's mark before
/// it has an owner (#2360).
#[test]
fn r_leaves_a_jar_another_spyc_marked_since_the_offer() {
    left_to_that_spyc(|dir, socket, pid| {
        let stem = socket.file_stem().unwrap().to_str().unwrap();
        let mark = dir.join("tokens").join(format!(".{stem}.starting"));
        let started = crate::proc_group::started_epoch_secs(pid).expect("its start");
        let said = serde_json::json!({ "pid": pid, "started": started });
        std::fs::write(mark, said.to_string()).expect("write that spyc's mark");
    });
}

/// `r` leaves a jar that `takes` gives another running spyc, by its pid, and
/// names that spyc.
fn left_to_that_spyc(takes: impl FnOnce(&Path, &Path, u32)) {
    let mut other = std::process::Command::new("sleep")
        .arg("600")
        .fork_spawn()
        .expect("a process to stand for that spyc");
    let pid = other.id();
    let (said, opened) = r_after(|dir, socket| takes(dir, socket, pid));
    let _ = other.kill();
    let _ = other.wait();
    assert!(!opened, "took back another spyc's jar: {said:?}");
    assert!(
        said.contains("none left to take back") && said.contains(&format!("held by spyc {pid}")),
        "{said:?}"
    );
}

/// A jar a handover has let go since the offer, for the spyc that takes its
/// session (#1965), is that one's.
#[test]
fn r_leaves_a_jar_a_handover_gives_since_the_offer() {
    let (said, opened) = r_after(|dir, socket| a_session_lists(dir, socket, None));
    assert!(
        !opened,
        "took back a jar on its way to another spyc: {said:?}"
    );
    assert!(said.contains("none left to take back"), "{said:?}");
}

/// `Esc` between `r` and the jars' answers leaves them: what lands after it
/// takes nothing back.
#[test]
fn esc_after_r_takes_nothing_back() {
    let dir = short_dir();
    crate::state::with_state_root(dir.path(), || {
        let (program, socket) = left_by_a_crash(dir.path());
        let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
        look(&mut app);
        drawn(&mut app);
        typed(&mut app, 'r');
        assert!(offering(&app), "premise: `r` waits for the jars");
        app.runtime
            .inputs_read
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        app.runtime.inputs_handled += 1;
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
            .unwrap();
        eventually("the jars' answers land", || {
            app.runtime
                .orphan_jars
                .asks
                .wait(std::time::Duration::from_millis(50))
        });
        app.apply_orphan_jars();
        let opened = app.runtime.project().pane_tabs.is_some();
        let ran = running(program);
        let _ = crate::pane::jar::orphans::discard(app.runtime.jar_place.clone(), &socket);
        assert!(matches!(app.state.mode, Mode::Normal), "a question went up");
        assert!(!opened, "`Esc` was typed, and the jar was taken back");
        assert!(ran, "its program ended");
    });
}

/// #2680: once `r` or `d` is typed the offer says that it asks the jars again,
/// so that one that doesn't answer isn't taken for a spyc that has hung.
#[test]
fn the_offer_says_that_it_asks_the_jars_again() {
    for answer in ['r', 'd'] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
            let found = vec![reported(dir.path(), "test", false)];
            app.runtime.orphan_results.land(found);
            assert!(app.apply_orphan_jars());
            drawn(&mut app);
            typed(&mut app, answer);
            assert!(offering(&app), "premise: no jar has answered yet");
            let rows = popup_rows(&on_screen(&mut app));
            assert!(rows.contains("Asking"), "after `{answer}`:\n{rows}");
            let dead = rows.contains("[r]") || rows.contains("[d]");
            assert!(!dead, "keys that do nothing are offered:\n{rows}");
            insta::assert_snapshot!(format!("offer_asks_again_{answer}"), rows);
        });
    }
}

/// The rows of `screen` a pop-up is on.
fn popup_rows(screen: &str) -> String {
    let rows = screen.lines().filter(|l| l.contains(['│', '┌', '└']));
    rows.map(str::trim).collect::<Vec<_>>().join("\n")
}

/// #2680: an offer another prompt holds back still names the jars other spycs
/// hold once it closes, though this spyc has taken every jar it was to offer.
#[test]
fn what_other_spycs_hold_is_said_though_nothing_is_left_to_offer() {
    for taken in [true, false] {
        let dir = short_dir();
        crate::state::with_state_root(dir.path(), || {
            let (_, socket) = left_by_a_crash(dir.path());
            let mut app = jar_app(dir.path(), built_jar(), crate::pane::jar::place::HOLD);
            app.state.mode = Mode::Prompting(Prompt::simple(PromptKind::RemoveConfirm, "asked"));
            let found = crate::pane::jar::orphans::Orphan {
                socket: socket.clone(),
                ..reported(dir.path(), "found", false)
            };
            let theirs = crate::pane::jar::orphans::Orphan {
                held_by: Some(crate::pane::jar::orphans::Lister::Here(4242)),
                ..reported(dir.path(), "theirs", false)
            };
            app.runtime.orphan_results.land(vec![found, theirs]);
            app.apply_orphan_jars();
            assert!(!offering(&app), "premise: the offer waits on the prompt");
            if taken {
                takes_back(&mut app, dir.path(), &socket);
            }
            app.state.flash = None;
            app.state.mode = Mode::Normal;
            assert!(app.offer_orphan_jars(), "nothing to draw");
            let shown = on_screen(&mut app);
            let said = app.flash_text().unwrap_or_default().to_owned();
            assert_eq!(offering(&app), !taken, "{shown}");
            app.state.mode = Mode::Normal;
            if !taken {
                takes_back(&mut app, dir.path(), &socket);
            }
            end(&mut app);
            let where_said = if taken { &said } else { &shown };
            assert!(where_said.contains("held by spyc 4242"), "{where_said}");
        });
    }
}
