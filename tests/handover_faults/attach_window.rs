//! #2102: `:attach` takes another session's projects or tabs once that
//! session's spyc has saved them as no running spyc's, let their jars go and
//! quit. A `spyc -r` started before the taking spyc has any of those jars
//! finds the session on its way: it marks it `running` and restores only a
//! copy, which names none of its jars, and the taker takes them all.
//!
//! The giver is held before it writes its answer (`release.answer`), the
//! taker is stopped there (`SIGSTOP`), and the giver let on, so its jars have
//! no owner for as long as the taker stands.

use super::detach_window::{Stopped, hold, kept_for, ownerless, signal, spyc_r_restores_a_copy};
use super::release::giver_and_asker;
use super::*;

/// `spyc -r` while the spyc that asked for `:attach <what>` stands with the
/// giver gone and none of the jars it gave taken yet.
fn spyc_r_mid_attach_restores_only_a_copy(what: &str) {
    let _turn = Turn::take();
    let (world, go) = World::pausing_spyc_at("release.answer");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (a, giver, name, gave, before) = giver_and_asker(&world, None);
    a.type_keys(format!(":attach {what} {name}\r").as_bytes());
    let gate = hold(&go, "the giving spyc's socket thread holds its answer");
    assert!(
        world
            .saved()
            .iter()
            .any(|m| m.name == name && m.pid.is_none()),
        "premise: the giver saved its session as no running spyc's: {:?}",
        world.saved()
    );
    let taker = Stopped::pids(vec![a.pid()]);
    drop(gate);
    eventually("the giving spyc quits", || !alive(giver), String::new);
    eventually(
        "premise: every jar it gave has no owner",
        || gave.iter().all(|j| ownerless(j)),
        String::new,
    );
    let _d = spyc_r_restores_a_copy(&world, &name, &gave);
    assert!(
        gave.iter().all(|j| ownerless(j)),
        "the -r spyc took a jar given to the :attach {what} taker"
    );
    drop(taker);
    kept_for(&world, &before, &gave, a.pid());
    eventually(
        "only the taker's saved session names the jars it took",
        || {
            let saved = world.saved();
            let mut naming = saved
                .iter()
                .filter(|m| m.jars.iter().any(|j| gave.contains(j)));
            naming.next().is_some_and(|m| m.pid == Some(a.pid())) && naming.next().is_none()
        },
        || format!("{:?}; {}", world.saved(), a.tail()),
    );
    no_check_fired(&world, &format!("after the :attach {what}"));
}

/// With a project on its way by `:attach project`, not yet taken.
#[test]
fn spyc_r_mid_attach_project_restores_only_a_copy() {
    spyc_r_mid_attach_restores_only_a_copy("project");
}

#[test]
fn spyc_r_mid_attach_tab_restores_only_a_copy() {
    spyc_r_mid_attach_restores_only_a_copy("tab");
}

/// The spyc that asks for an `:attach` holds the other session's handover
/// lock from before it is answered until that session's file has gone, so a
/// `spyc -r` at any moment between finds the session on its way. Looked at
/// as the giver has saved its session and not yet answered, and as the taker
/// saves what it took, that file still there.
#[test]
fn an_attach_holds_the_sessions_handover_lock_until_it_has_taken_it() {
    let _turn = Turn::take();
    let (mut world, answering) = World::pausing_spyc_at("release.answer");
    world.spyc_pausing = Some("release.answer,session.writing".into());
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let saving = answering.with_file_name("session.writing");
    let (a, _giver, name, gave, before) = giver_and_asker(&world, None);
    a.type_keys(format!(":attach project {name}\r").as_bytes());
    let gate = hold(
        &answering,
        "the giving spyc's socket thread holds its answer",
    );
    let as_it_answers = handover_held(&world);
    make_fifo(&saving);
    drop(gate);
    let gate = hold(&saving, "the taking spyc saves what it took");
    let given_is_saved = world.saved().iter().any(|m| m.name == name);
    let as_it_takes = handover_held(&world);
    // Any later save goes on.
    std::fs::remove_file(&saving).unwrap();
    drop(gate);
    assert!(as_it_answers, "no lock is held as the giver answers");
    assert!(given_is_saved, "premise: the session's file is still there");
    assert!(as_it_takes, "no lock is held as the taker saves");
    kept_for(&world, &before, &gave, a.pid());
    eventually(
        "the lock let go once the session is taken",
        || !handover_held(&world),
        || a.tail(),
    );
    no_check_fired(&world, "after the :attach");
}

/// A terminal attached to the session named, drawing it.
fn attached_to(world: &World, name: &str) -> Spyc {
    let home = world.home("attach-home", 0);
    let client = Spyc::start(
        world,
        Path::new(env!("CARGO_BIN_EXE_spyc")),
        (&home, &world.root),
        &["attach", name],
        None,
    );
    client.wait_drawn("beta-files.txt");
    client
}

/// The user says yes, once `a` asks, to taking a session a terminal has.
pub fn yes_take_it(a: &Spyc) {
    a.wait_drawn("another");
    a.type_keys(b"y");
}

/// The attached terminal `client` ends saying that its session `name` moved
/// into another spyc, and not that `spyc -r` brings it back.
fn says_only_that_it_moved(client: &mut Spyc, name: &str) {
    let _ = client.exit();
    let text = client.text();
    assert!(
        text.contains(&format!("session {name} moved into another spyc")),
        "premise: the session's spyc says where it went: {}",
        client.tail()
    );
    assert!(
        !text.contains("still has programs running"),
        "a session another spyc has is one to bring back: {}",
        client.tail()
    );
}

/// A terminal attached to a session that another spyc takes with
/// `:attach <what>` ends before the taker has any of its jars, the session's
/// file still there.
fn a_terminal_that_ends_mid_attach(what: &str) {
    let _turn = Turn::take();
    let (world, go) = World::pausing_spyc_at("release.answer");
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (a, _giver, name, gave, before) = giver_and_asker(&world, None);
    let mut client = attached_to(&world, &name);
    a.type_keys(format!(":attach {what} {name}\r").as_bytes());
    yes_take_it(&a);
    let gate = hold(&go, "the giving spyc's socket thread holds its answer");
    let taker = Stopped::pids(vec![a.pid()]);
    drop(gate);
    says_only_that_it_moved(&mut client, &name);
    assert!(
        gave.iter().all(|j| ownerless(j)) && world.saved().iter().any(|m| m.name == name),
        "premise: the taker has no jar yet, and the session's file is there"
    );
    drop(taker);
    kept_for(&world, &before, &gave, a.pid());
    no_check_fired(&world, &format!("after the :attach {what}"));
}

#[test]
fn a_terminal_whose_session_another_spyc_takes_isnt_told_to_restore_it() {
    a_terminal_that_ends_mid_attach("project");
}

#[test]
fn a_terminal_whose_tabs_another_spyc_takes_isnt_told_to_restore_them() {
    a_terminal_that_ends_mid_attach("tab");
}

/// Nor is one told so once the taker has the jars and a file of the session
/// stays, as one does whose taker couldn't remove it: here a copy put back.
#[test]
fn a_terminal_whose_session_another_spyc_has_isnt_told_to_restore_it() {
    let _turn = Turn::take();
    let (mut world, answering) = World::pausing_spyc_at("release.answer");
    world.spyc_pausing = Some("release.answer,attach.ended".into());
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let ended = answering.with_file_name("attach.ended");
    let (a, _giver, name, gave, before) = giver_and_asker(&world, None);
    let mut client = attached_to(&world, &name);
    make_fifo(&ended);
    a.type_keys(format!(":attach project {name}\r").as_bytes());
    yes_take_it(&a);
    let gate = hold(
        &answering,
        "the giving spyc's socket thread holds its answer",
    );
    let named = format!("\"name\": \"{name}\"");
    let (file, saved) = std::fs::read_dir(world.state().join("spyc/sessions"))
        .unwrap()
        .flatten()
        .filter_map(|e| Some((e.path(), std::fs::read_to_string(e.path()).ok()?)))
        .find(|(_, text)| text.contains(&named))
        .expect("premise: the giver saved its session");
    drop(gate);
    let gate = hold(&ended, "the client has seen its session end");
    kept_for(&world, &before, &gave, a.pid());
    eventually("the session's file goes", || !file.exists(), || a.tail());
    eventually(
        "the lock let go once the session is taken",
        || !handover_held(&world),
        || a.tail(),
    );
    std::fs::write(&file, saved).unwrap();
    std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    drop(gate);
    says_only_that_it_moved(&mut client, &name);
    std::fs::remove_file(&file).unwrap();
    no_check_fired(&world, "after the :attach project");
}

/// A terminal attached to a session whose spyc is killed is told that its
/// tabs' programs still run and that `spyc -r` brings it back: no other spyc
/// takes it, and its jars have no owner.
#[test]
fn a_terminal_whose_sessions_spyc_is_killed_is_told_to_restore_it() {
    let _turn = Turn::take();
    let world = World::new();
    CHECKED.with(|c| *c.borrow_mut() = Some(world.state()));
    let (_a, giver, name, _gave, before) = giver_and_asker(&world, None);
    let mut client = attached_to(&world, &name);
    signal(giver, rustix::process::Signal::KILL);
    let _ = client.exit();
    let hint = format!("the saved session {name} still has programs running");
    assert!(
        client.text().contains(&hint),
        "nothing says how to bring it back: {}",
        client.tail()
    );
    assert!(
        before.jars.values().all(|p| alive(*p)),
        "a program ended with the session's spyc"
    );
}

/// Whether a spyc holds a session's handover lock, as a `spyc -r` reads it:
/// a `.handover` file beside the saved sessions that can't be shared.
fn handover_held(world: &World) -> bool {
    use rustix::fs::{FlockOperation, flock};
    std::fs::read_dir(world.state().join("spyc/sessions"))
        .unwrap()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "handover"))
        .filter_map(|e| std::fs::File::open(e.path()).ok())
        .any(|lock| flock(&lock, FlockOperation::NonBlockingLockShared).is_err())
}
