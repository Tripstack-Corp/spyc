//! #2102: `:attach` takes another session's projects or tabs once that
//! session's spyc has saved them as no running spyc's, let their jars go and
//! quit. A `spyc -r` started before the taking spyc has any of those jars
//! finds the session on its way: it marks it `running` and restores only a
//! copy, which names none of its jars, and the taker takes them all.
//!
//! The giver is held before it writes its answer (`release.answer`), the
//! taker is stopped there (`SIGSTOP`), and the giver let on, so its jars have
//! no owner for as long as the taker stands.

use super::detach_window::{Stopped, hold, kept_for, ownerless, spyc_r_restores_a_copy};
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

/// The refuter's probe A2.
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
