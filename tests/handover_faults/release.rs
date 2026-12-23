//! A spyc giving its session up (`spyc/release`, asked by an `:attach`):
//! its jars go only with an answer written whole, and a release that fails
//! leaves the session as it was (#1943, #1947).

use super::*;

/// A session `^d` detached from a plain spyc running [`TABS`] tabs, whose
/// spyc in the session's jar has `fault` (`SPYC_HANDOVER_FAULT`), and a
/// plain spyc running [`TABS`] tabs of its own to ask for it: the asking
/// spyc, the giving spyc's pid, the session's name, the jars it would give
/// up, and every jar that runs.
pub fn giver_and_asker(
    world: &World,
    fault: Option<&str>,
) -> (Spyc, i32, String, Vec<PathBuf>, Before) {
    let spyc = Path::new(env!("CARGO_BIN_EXE_spyc"));
    let _ = std::process::Command::new(spyc)
        .arg("--version")
        .fork_output();
    let (mut b, _) = plain(world, spyc, ("hb", "beta"), Runs::Tabs, fault);
    let theirs = running(world, &[(b.pid(), TABS)]);
    b.type_keys(b"\x04");
    assert!(b.exit().success(), "the ^d failed: {}", b.tail());
    eventually(
        "the session's jar runs",
        || world.sessions().len() == 1,
        String::new,
    );
    let socket = world.sessions().remove(0);
    let name = socket.file_stem().unwrap().to_string_lossy().into_owned();
    let giver = answered_pid(&socket, "program_pid");
    let gave: Vec<PathBuf> = theirs.jars.keys().cloned().collect();
    wait_owned(world, &gave, giver);
    let (a, _) = plain(world, spyc, ("ha", "alpha"), Runs::Tabs, None);
    let before = running(world, &[(giver, TABS), (a.pid(), TABS)]);
    (a, giver, name, gave, before)
}

/// #1943: a spyc giving its session up (`spyc/release`) lets no jar go
/// before the write of its answer to the spyc that asked has returned. Here
/// its socket thread stands just after that write (`release.written`), and
/// it is killed as it lets its first jar go (`release.released:1`). Had it
/// let that jar go before then, with the answer unsent, it could die with it
/// unsent: the taker, never answered, would take back none of the jars it
/// gave up, and they would be left to no one.
#[test]
fn a_release_lets_no_jar_go_before_its_answer_is_sent() {
    let _turn = Turn::take();
    let (world, fifo) = World::pausing_spyc_at("release.written");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (a, giver, name, gave, before) = giver_and_asker(&world, Some("release.released:1"));
    a.type_keys(format!(":attach project {name}\r").as_bytes());
    let said = || log_of(&world, giver);
    let seen = || {
        format!(
            "the giver {}, its log {:?}; {}",
            if alive(giver) { "runs" } else { "has died" },
            said(),
            a.tail()
        )
    };
    // The giver has answered, and its socket thread stands past the write;
    // one that lets its jars go meanwhile dies at the fault, perhaps before
    // the FIFO is seen open.
    let mut gate = None;
    eventually(
        "the giving spyc stands at release.written, or dies",
        || {
            gate = gate.take().or_else(|| opened_to_write(&fifo));
            gate.is_some() || !alive(giver)
        },
        seen,
    );
    eventually(
        "the giving spyc waits for its answer to be sent, or dies",
        || said().contains("waiting for its answer to spyc/release to be sent") || !alive(giver),
        seen,
    );
    if !alive(giver) {
        eventually(
            "the jars it gave up hear it go",
            || gave.iter().all(|s| pid_of(s, "owner_pid") != Some(giver)),
            String::new,
        );
    }
    let owners: Vec<_> = gave
        .iter()
        .map(|s| (described(s, "owner"), described(s, "owner_pid")))
        .collect();
    assert!(
        alive(giver),
        "the giving spyc let a jar go before the write of its answer to spyc/release had \
         returned, and died at release.released:1: owners {owners:?}; its log {:?}; {}",
        said(),
        a.tail()
    );
    assert!(
        gave.iter().all(|s| pid_of(s, "owner_pid") == Some(giver)),
        "the giving spyc let a jar go before the write of its answer to spyc/release had \
         returned: owners {owners:?}; its log {:?}",
        said()
    );
    drop(gate);
    eventually(
        "the giving spyc dies at release.released:1",
        || !alive(giver),
        || a.tail(),
    );
    assert!(
        world.fault_said(giver, "release.released:1", ""),
        "the giving spyc died, but not at release.released:1"
    );
    let all: Vec<PathBuf> = before.jars.keys().cloned().collect();
    wait_owned(&world, &all, a.pid());
    no_check_fired(&world, "after the release");
}

/// The giving spyc `giver`, asked for its session by `a`, has kept it: it
/// runs, says the handover wasn't confirmed, holds every jar it was to give
/// up, connected, and has saved the session `name` as its own again; the
/// asking spyc has said it took nothing, and holds only its own jars.
fn kept(world: &World, a: &Spyc, (giver, name): (i32, &str), gave: &[PathBuf], before: &Before) {
    let said = || log_of(world, giver);
    let owners = || -> Vec<_> {
        (before.jars.keys())
            .map(|s| (s.clone(), described(s, "owner"), pid_of(s, "owner_pid")))
            .collect()
    };
    eventually(
        "the giving spyc says the handover wasn't confirmed, or quits",
        || said().contains("wasn't confirmed") || !alive(giver),
        || format!("its log {:?}; {}", said(), a.tail()),
    );
    assert!(
        alive(giver),
        "the giving spyc quit with its answer unconfirmed: owners {:?}; its log {:?}; {}",
        owners(),
        said(),
        a.tail()
    );
    eventually(
        "the asking spyc says what became of its attach",
        || squeezed(&a.text()).contains(&format!("attachproject{name}:")),
        || a.tail(),
    );
    let owners = owners();
    for (jar, owner, pid) in &owners {
        let theirs = if gave.contains(jar) { giver } else { a.pid() };
        assert!(
            *pid == Some(theirs) && owner.as_deref().is_some_and(|o| o.starts_with("connected")),
            "a jar left its spyc {theirs} with the handover unconfirmed: owners {owners:?}; \
             the giver's log {:?}",
            said()
        );
    }
    let saved = world.saved();
    assert!(
        saved.iter().any(|m| m.name == name && m.pid == Some(giver)),
        "the giving spyc didn't save {name} as its own again: {saved:?}"
    );
}

/// The owner's ruling on #1943: a spyc whose answer to `spyc/release` isn't
/// written within its wait (its socket thread held before the write, the
/// wait cut to a second) closes the asking connection and keeps its
/// session: every jar its own, connected, the spyc running, saying the
/// handover wasn't confirmed. The asking spyc takes nothing; when it asks
/// again, the answer written, it takes the session whole.
#[test]
fn a_release_whose_answer_isnt_written_in_time_keeps_the_session() {
    let _turn = Turn::take();
    let (mut world, fifo) = World::pausing_spyc_at("release.answer");
    world.release_wait_ms = Some("1000");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (a, giver, name, gave, before) = giver_and_asker(&world, None);
    a.type_keys(format!(":attach project {name}\r").as_bytes());
    let mut gate = None;
    eventually(
        "the giving spyc stands at release.answer, or quits",
        || {
            gate = gate.take().or_else(|| opened_to_write(&fifo));
            gate.is_some() || !alive(giver)
        },
        || format!("its log {:?}; {}", log_of(&world, giver), a.tail()),
    );
    kept(&world, &a, (giver, &name), &gave, &before);
    // Let the write go on: the connection is closed, and it fails.
    drop(gate);
    a.type_keys(format!(":attach project {name}\r").as_bytes());
    let all: Vec<PathBuf> = before.jars.keys().cloned().collect();
    wait_owned(&world, &all, a.pid());
    eventually("the giving spyc quits", || !alive(giver), || a.tail());
    no_check_fired(&world, "after the release");
}

/// The owner's ruling on #1943: a spyc whose answer to `spyc/release` fails
/// to be written (`probe.release-unwritten`) keeps its session as above,
/// and the asking spyc takes nothing.
#[test]
fn a_release_whose_answer_fails_to_be_written_keeps_the_session() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (a, giver, name, gave, before) = giver_and_asker(&world, Some("probe.release-unwritten"));
    a.type_keys(format!(":attach project {name}\r").as_bytes());
    kept(&world, &a, (giver, &name), &gave, &before);
    no_check_fired(&world, "after the release");
}

/// #1947: a write of the answer to `spyc/release` that fails part-way
/// (`probe.release-part-written`) closes the asking connection: the asking
/// spyc reads its end inside the answer and takes nothing, and the giving
/// spyc keeps its session as above.
#[test]
fn a_release_whose_answer_is_written_part_way_keeps_the_session() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (a, giver, name, gave, before) =
        giver_and_asker(&world, Some("probe.release-part-written"));
    a.type_keys(format!(":attach project {name}\r").as_bytes());
    kept(&world, &a, (giver, &name), &gave, &before);
    let said = log_of(&world, giver);
    assert!(
        said.contains("part-way"),
        "not the part-way write: {said:?}"
    );
    let shown = squeezed(&a.text());
    assert!(
        !shown.contains(&format!("attached{name}")) && shown.contains("fillwholebuffer"),
        "the asking spyc didn't read the end of the connection inside the answer: {}",
        a.tail()
    );
    let saved = world.saved();
    assert!(
        !(saved.iter()).any(|m| m.pid == Some(a.pid()) && gave.iter().any(|j| m.jars.contains(j))),
        "the asking spyc saved a jar of the session its giver kept: {saved:?}"
    );
    no_check_fired(&world, "after the release");
}

/// #1947: a write of the answer to `spyc/release` that fails part-way
/// closes the asking connection itself, rather than leaving its end to
/// whenever the giving spyc drops its copies of it. Here the giving spyc's
/// socket thread stands just after the failed write (`release.written`),
/// before its word and before anything is dropped: the asking spyc reads the
/// connection's end inside the answer, not its own read timeout, and takes
/// nothing; once the giving spyc goes on, it keeps its session.
#[test]
fn a_release_written_part_way_closes_the_asking_connection_itself() {
    let _turn = Turn::take();
    let (world, fifo) = World::pausing_spyc_at("release.written");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (a, giver, name, gave, before) =
        giver_and_asker(&world, Some("probe.release-part-written"));
    a.type_keys(format!(":attach project {name}\r").as_bytes());
    let said = || log_of(&world, giver);
    let mut gate = None;
    // The giving spyc says its handover wasn't confirmed only past the point,
    // so that word ends the wait too: one that went past without standing
    // fails on the assertion below, not at the hang guard.
    eventually(
        "the giving spyc stands at release.written, quits, or goes past it",
        || {
            gate = gate.take().or_else(|| opened_to_write(&fifo));
            gate.is_some() || !alive(giver) || said().contains("wasn't confirmed")
        },
        || format!("its log {:?}; {}", said(), a.tail()),
    );
    eventually(
        "the asking spyc says what became of its attach",
        || squeezed(&a.text()).contains(&format!("attachproject{name}:")),
        || a.tail(),
    );
    assert!(
        alive(giver) && !said().contains("wasn't confirmed"),
        "the giving spyc didn't stand at release.written: its log {:?}",
        said()
    );
    let shown = squeezed(&a.text());
    let refused = format!("attachproject{name}:");
    let answer: String =
        (shown.rfind(&refused)).map_or_default(|at| shown[at..].chars().take(200).collect());
    assert!(
        !shown.contains(&format!("attached{name}")) && answer.contains("fillwholebuffer"),
        "the asking spyc didn't read the end of the connection while the giving spyc stood \
         after its part-way write: it said {answer:?}; {}",
        a.tail()
    );
    drop(gate);
    kept(&world, &a, (giver, &name), &gave, &before);
    assert!(
        said().contains("part-way"),
        "not the part-way write: {:?}",
        said()
    );
    let saved = world.saved();
    assert!(
        !(saved.iter()).any(|m| m.pid == Some(a.pid()) && gave.iter().any(|j| m.jars.contains(j))),
        "the asking spyc saved a jar of the session its giver kept: {saved:?}"
    );
    nothing_lost(&world, &before, "after the part-way write");
    no_check_fired(&world, "after the release");
}

/// The owner's ruling on #1943, on a write that really fails: the asking
/// spyc is killed while the giving spyc's socket thread stands before the
/// write of its answer to `spyc/release` (`release.answer`), so the write
/// meets a closed connection. The giving spyc keeps its session: every jar
/// its own, connected, the spyc running, saying the write failed, and the
/// session saved as its own, never as released.
#[test]
fn a_release_whose_asker_is_gone_when_its_answer_is_written_keeps_the_session() {
    let _turn = Turn::take();
    let (mut world, fifo) = World::pausing_spyc_at("release.answer");
    // Past what the test holds the write for, so the write decides, not the
    // wait.
    world.release_wait_ms = Some("60000");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (mut a, giver, name, gave, _) = giver_and_asker(&world, None);
    a.type_keys(format!(":attach project {name}\r").as_bytes());
    let said = || log_of(&world, giver);
    let mut gate = None;
    eventually(
        "the giving spyc stands at release.answer, or quits",
        || {
            gate = gate.take().or_else(|| opened_to_write(&fifo));
            gate.is_some() || !alive(giver)
        },
        || format!("its log {:?}; {}", said(), a.tail()),
    );
    assert!(
        alive(giver),
        "the giving spyc quit before it wrote its answer: its log {:?}",
        said()
    );
    let asker = rustix::process::Pid::from_raw(a.pid()).unwrap();
    rustix::process::kill_process(asker, rustix::process::Signal::KILL).unwrap();
    let _ = a.exit();
    drop(gate);
    eventually(
        "the giving spyc says the handover wasn't confirmed, or quits",
        || said().contains("wasn't confirmed") || !alive(giver),
        said,
    );
    let owners: Vec<_> = (gave.iter())
        .map(|s| (s.clone(), described(s, "owner"), pid_of(s, "owner_pid")))
        .collect();
    assert!(
        alive(giver),
        "the giving spyc quit after its answer failed to be written: owners {owners:?}; \
         its log {:?}",
        said()
    );
    assert!(
        said().contains("its write failed"),
        "the giving spyc kept its session, but not for its failed write: its log {:?}",
        said()
    );
    for (_, owner, pid) in &owners {
        assert!(
            *pid == Some(giver) && owner.as_deref().is_some_and(|o| o.starts_with("connected")),
            "a jar left the giving spyc {giver} after its answer failed to be written: \
             owners {owners:?}; its log {:?}",
            said()
        );
    }
    let saved = world.saved();
    assert!(
        saved.iter().any(|m| m.name == name && m.pid == Some(giver)),
        "the giving spyc didn't save {name} as its own again: {saved:?}"
    );
    assert!(
        !saved.iter().any(|m| m.name == name && m.pid.is_none()),
        "the giving spyc saved {name} as released: {saved:?}"
    );
    no_check_fired(&world, "after the release");
}

/// The owner's ruling on #1943, at the end of the wait: a spyc that keeps its
/// session because its answer to `spyc/release` wasn't written in time (its
/// socket thread held at `release.answer`, the wait cut to a second) closes
/// the asking connection, so the answer, written after while the asking
/// spyc still waits, never reaches it. The asking spyc takes nothing, and
/// saves none of the kept session's jars as its own.
#[test]
fn an_answer_written_after_its_release_was_kept_is_taken_by_no_one() {
    let _turn = Turn::take();
    let (mut world, fifo) = World::pausing_spyc_at("release.answer");
    world.release_wait_ms = Some("1000");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (a, giver, name, gave, before) = giver_and_asker(&world, None);
    a.type_keys(format!(":attach project {name}\r").as_bytes());
    let said = || log_of(&world, giver);
    let mut gate = None;
    eventually(
        "the giving spyc stands at release.answer, or quits",
        || {
            gate = gate.take().or_else(|| opened_to_write(&fifo));
            gate.is_some() || !alive(giver)
        },
        || format!("its log {:?}; {}", said(), a.tail()),
    );
    eventually(
        "the giving spyc says the handover wasn't confirmed, or quits",
        || said().contains("wasn't confirmed") || !alive(giver),
        said,
    );
    // The asking spyc's own wait (30 s) runs on: the write goes now.
    drop(gate);
    let attached = format!("attached{name}");
    let refused = format!("attachproject{name}:");
    eventually(
        "the asking spyc says what became of its attach",
        || {
            let shown = squeezed(&a.text());
            shown.contains(&attached) || shown.contains(&refused)
        },
        || a.tail(),
    );
    assert!(
        !squeezed(&a.text()).contains(&attached),
        "the asking spyc took a session its giver kept: the giver's log {:?}; {}",
        said(),
        a.tail()
    );
    kept(&world, &a, (giver, &name), &gave, &before);
    let saved = world.saved();
    assert!(
        !(saved.iter()).any(|m| m.pid == Some(a.pid()) && gave.iter().any(|j| m.jars.contains(j))),
        "the asking spyc saved a jar of the session its giver kept: {saved:?}"
    );
    no_check_fired(&world, "after the release");
}

/// #1945: a spyc whose socket thread stops waiting for its loop to take up
/// `spyc/release` (here at once) tells the asking spyc it didn't answer;
/// the loop, taking the release up after, keeps its session: every jar its
/// own, connected, the spyc running, saying the handover wasn't confirmed.
/// The asking spyc takes nothing.
#[test]
fn a_release_taken_up_after_its_socket_thread_gave_up_keeps_the_session() {
    let _turn = Turn::take();
    let mut world = World::new();
    world.release_loop_wait_ms = Some("0");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (a, giver, name, gave, before) = giver_and_asker(&world, None);
    a.type_keys(format!(":attach project {name}\r").as_bytes());
    kept(&world, &a, (giver, &name), &gave, &before);
    no_check_fired(&world, "after the release");
}

/// #1947: the end of a giving spyc's wait for its answer to `spyc/release`
/// to be written cancels only a write that hasn't begun. Here its socket
/// thread stands just after the write returned (`release.written`), the wait
/// cut to a second, so the write had begun when the wait ended, and it
/// decides: the giving spyc doesn't keep the session the asking spyc took,
/// but lets every jar go once it hears the write went, and quits. The asking
/// spyc takes every jar back, and no program starts again.
#[test]
fn a_release_whose_write_began_before_its_wait_ended_goes_as_written() {
    let _turn = Turn::take();
    let (mut world, fifo) = World::pausing_spyc_at("release.written");
    world.release_wait_ms = Some("1000");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (a, giver, name, gave, before) = giver_and_asker(&world, None);
    a.type_keys(format!(":attach project {name}\r").as_bytes());
    let said = || log_of(&world, giver);
    let mut gate = None;
    eventually(
        "the giving spyc stands at release.written, or quits",
        || {
            gate = gate.take().or_else(|| opened_to_write(&fifo));
            gate.is_some() || !alive(giver)
        },
        || format!("its log {:?}; {}", said(), a.tail()),
    );
    eventually(
        "the giving spyc's wait ends: the write decides, or it keeps",
        || {
            said().contains("the write decides")
                || said().contains("wasn't confirmed")
                || !alive(giver)
        },
        said,
    );
    assert!(
        alive(giver) && !said().contains("wasn't confirmed"),
        "the giving spyc kept a session whose answer it had written: its log {:?}; owners {:?}; {}",
        said(),
        (gave.iter())
            .map(|s| (described(s, "owner"), described(s, "owner_pid")))
            .collect::<Vec<_>>(),
        a.tail()
    );
    eventually(
        "the asking spyc says it attached",
        || squeezed(&a.text()).contains(&format!("attached{name}")),
        || a.tail(),
    );
    assert!(
        gave.iter().all(|s| pid_of(s, "owner_pid") == Some(giver)),
        "the giving spyc let a jar go before it heard how the write went: its log {:?}",
        said()
    );
    drop(gate);
    eventually("the giving spyc quits", || !alive(giver), said);
    let all: Vec<PathBuf> = before.jars.keys().cloned().collect();
    wait_owned(&world, &all, a.pid());
    nothing_lost(&world, &before, "after the release");
    no_check_fired(&world, "after the release");
}

/// #1947: the giving spyc's socket thread panics just after the last byte of
/// its answer to `spyc/release` (`probe.release-panic-written`). The answer
/// went, so the release goes as written: the giving spyc doesn't keep the
/// session the asking spyc took, but lets every jar go and quits, and the
/// asking spyc takes every jar back with no program started again.
#[test]
fn a_release_whose_socket_thread_panics_after_its_answer_goes_as_written() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (a, giver, name, gave, before) =
        giver_and_asker(&world, Some("probe.release-panic-written"));
    a.type_keys(format!(":attach project {name}\r").as_bytes());
    let said = || log_of(&world, giver);
    eventually(
        "the giving spyc quits, or keeps",
        || !alive(giver) || said().contains("wasn't confirmed"),
        said,
    );
    assert!(
        !said().contains("wasn't confirmed"),
        "the giving spyc kept a session whose answer it had written: its log {:?}; owners {:?}; {}",
        said(),
        (gave.iter())
            .map(|s| (described(s, "owner"), described(s, "owner_pid")))
            .collect::<Vec<_>>(),
        a.tail()
    );
    eventually(
        "the asking spyc says it attached",
        || squeezed(&a.text()).contains(&format!("attached{name}")),
        || a.tail(),
    );
    let all: Vec<PathBuf> = before.jars.keys().cloned().collect();
    wait_owned(&world, &all, a.pid());
    nothing_lost(&world, &before, "after the release");
    no_check_fired(&world, "after the release");
}

/// #1947: the giving spyc's socket thread panics part-way through its
/// answer to `spyc/release` (`probe.release-panic-part`). The answer didn't
/// go, so the panic is a failed write: the giving spyc keeps its session and
/// closes the asking connection, and the asking spyc reads its end inside
/// the answer and takes nothing.
#[test]
fn a_release_whose_socket_thread_panics_part_way_keeps_the_session() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (a, giver, name, gave, before) = giver_and_asker(&world, Some("probe.release-panic-part"));
    a.type_keys(format!(":attach project {name}\r").as_bytes());
    kept(&world, &a, (giver, &name), &gave, &before);
    let said = log_of(&world, giver);
    assert!(
        said.contains("its write failed: it panicked with"),
        "the panic wasn't read as a failed write: {said:?}"
    );
    let shown = squeezed(&a.text());
    assert!(
        !shown.contains(&format!("attached{name}")) && shown.contains("fillwholebuffer"),
        "the asking spyc didn't read the end of the connection inside the answer: {}",
        a.tail()
    );
    nothing_lost(&world, &before, "after the panic");
    no_check_fired(&world, "after the release");
}

/// The asking spyc's word on its attach: `Some(true)` attached, `Some(false)`
/// refused (with what it said), `None` nothing yet.
fn r1947_asker(a: &Spyc, name: &str) -> (Option<bool>, String) {
    let s = squeezed(&a.text());
    if s.contains(&format!("attached{name}")) {
        return (Some(true), String::new());
    }
    let refused = format!("attachproject{name}:");
    match s.rfind(&refused) {
        Some(at) => (Some(false), s[at..].chars().take(220).collect()),
        None => (None, String::new()),
    }
}

/// The saved sessions of a running spyc that name a jar in `gave`, by pid.
fn r1947_claims(world: &World, gave: &[PathBuf]) -> Vec<(Option<i32>, String)> {
    (world.saved().into_iter())
        .filter(|m| m.running() && gave.iter().any(|j| m.jars.contains(j)))
        .map(|m| (m.pid, m.name))
        .collect()
}

/// #1947: the write has begun (`probe.release-slow-write` sleeps 3 s after
/// the begin) when the 1 s wait ends. The write decides: the giver goes, the
/// asker takes all, exactly one spyc holds the jars.
#[test]
fn r1947_a_write_under_way_when_the_wait_ends_decides() {
    let _turn = Turn::take();
    let mut world = World::new();
    world.release_wait_ms = Some("1000");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (a, giver, name, gave, before) = giver_and_asker(&world, Some("probe.release-slow-write"));
    a.type_keys(format!(":attach project {name}\r").as_bytes());
    let said = || log_of(&world, giver);
    eventually(
        "the giver's wait ends",
        || {
            said().contains("the write decides")
                || said().contains("wasn't confirmed")
                || !alive(giver)
        },
        said,
    );
    eprintln!("R1947-A giver log at the wait's end: {:?}", said());
    assert!(
        said().contains("the write decides"),
        "the wait didn't hand the write the outcome: {:?}",
        said()
    );
    eventually(
        "the asker says",
        || r1947_asker(&a, &name).0.is_some(),
        || a.tail(),
    );
    eprintln!("R1947-A asker: {:?}", r1947_asker(&a, &name));
    assert_eq!(r1947_asker(&a, &name).0, Some(true), "{}", a.tail());
    eventually("the giving spyc quits", || !alive(giver), said);
    assert!(
        !said().contains("wasn't confirmed"),
        "the giver kept: {:?}",
        said()
    );
    let all: Vec<PathBuf> = before.jars.keys().cloned().collect();
    wait_owned(&world, &all, a.pid());
    nothing_lost(&world, &before, "after the release");
    let claims = r1947_claims(&world, &gave);
    eprintln!(
        "R1947-A claims on the given jars: {claims:?}; asker {}",
        a.pid()
    );
    assert!(
        claims.iter().all(|(p, _)| *p == Some(a.pid())),
        "two claims: {claims:?}"
    );
    no_check_fired(&world, "after the release");
}
