//! #2588: a start whose jar stops partway through sending a message lets go of
//! it as soon as its tab wants the start no more, as a quit has it: the rest of
//! a message has an hour otherwise, and a quit waits for every start.

use std::io::Write as _;
use std::ops::ControlFlow;
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use spyc_jar::proto::{self, Msg, Role, reason};

use super::test_dir::TestDir;
use super::tests::place_in;
use super::{Watch, end_held, spec_for, starting_watched, take_back_or_look, tokens};
use crate::pane::earlier::Earlier;

/// How often a wait here looks again.
const LOOK: Duration = Duration::from_millis(50);
/// Long enough for a start to be in its read of half a message.
const IN_ITS_READ: Duration = Duration::from_millis(300);

/// The message the jar stops partway through.
#[derive(Clone, Copy, Debug, PartialEq)]
enum In {
    /// To its owner, taking it back.
    Welcome,
    /// To a look at who owns it, once it has refused a second owner.
    Description,
    /// To the owner taking it back.
    Snapshot,
    /// To a restart, once its kill has gone.
    Exit,
}

fn welcome() -> Msg {
    Msg::Welcome {
        version: proto::VERSION,
        child_pid: 0,
        head: 0,
        base: 0,
        rows: 24,
        cols: 80,
    }
}

/// A jar at `socket` that writes half of the message `at` names and no more,
/// its connections open, and says on `half` that it has. It serves until its
/// listener's process ends.
fn jar_that_stops(socket: &Path, at: In, half: mpsc::Sender<()>) {
    let listener = UnixListener::bind(socket).unwrap();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut conn) = conn else { continue };
            let Ok(Some(Msg::Hello { role, .. })) = proto::read_msg(&mut conn) else {
                continue;
            };
            let stops = match (at, role) {
                (In::Description, Role::Owner) => {
                    let refused = Msg::Refused {
                        reason: reason::OWNER_PRESENT,
                        why: "it has an owner".into(),
                    };
                    let _ = proto::write_msg(&mut conn, &refused);
                    continue;
                }
                (In::Welcome, _) => welcome(),
                (In::Description, _) => {
                    let _ = proto::write_msg(&mut conn, &welcome());
                    let _ = proto::read_msg(&mut conn);
                    Msg::Description {
                        fields: vec![("owner".into(), "connected".into())],
                    }
                }
                (In::Snapshot, _) => {
                    let _ = proto::write_msg(&mut conn, &welcome());
                    while !matches!(proto::read_msg(&mut conn), Ok(Some(Msg::FetchSnapshot))) {}
                    Msg::Snapshot(None)
                }
                (In::Exit, _) => {
                    let _ = proto::write_msg(&mut conn, &welcome());
                    while !matches!(proto::read_msg(&mut conn), Ok(Some(Msg::Ack { .. }))) {}
                    Msg::Exited {
                        code: 0,
                        signaled: false,
                    }
                }
            };
            let frame = proto::encode(&stops);
            let _ = conn.write_all(&frame[..frame.len() / 2]);
            let _ = half.send(());
            // Until the start lets go of the connection.
            while let Ok(Some(_)) = proto::read_msg(&mut conn) {}
        }
    });
}

/// A start on a worker, whose jar stops `at` its message: once its tab's
/// stand-in has gone, as at a quit, it returns, its tab's jar not had.
fn gives_up(at: In) {
    let dir = TestDir::new("jf");
    let place = place_in(dir.path(), "/nonexistent".into());
    place.prepare().unwrap();
    let socket = place.socket("ffff");
    tokens::save(&place, &socket, b"t").unwrap();
    let (half, stopped) = mpsc::channel();
    jar_that_stops(&socket, at, half);
    let (stand_in, watch) = starting_watched("", Some(&socket), (24, 80));
    let (done, ended) = mpsc::channel();
    let started = socket.clone();
    std::thread::spawn(move || {
        let _ = done.send(starts(at, place, &started, watch));
    });
    let mut patience = crate::patience::Patience::new(format!("the jar to stop in its {at:?}"));
    while stopped.recv_timeout(LOOK).is_err() {
        patience.tick(String::new);
    }
    // The start is in its read of the half message, which nothing shows.
    std::thread::sleep(IN_ITS_READ);
    assert!(
        ended.try_recv().is_err(),
        "premise: the start waits for the rest, its tab still there"
    );
    drop(stand_in);
    let mut patience = crate::patience::Patience::new(format!(
        "a start nobody wants to let go of a jar stopped in its {at:?}"
    ));
    let had = loop {
        if let Ok(had) = ended.recv_timeout(LOOK) {
            break had;
        }
        patience.tick(String::new);
    };
    std::fs::remove_file(&socket).unwrap();
    assert!(!had, "{at:?}: the start says it had its jar");
}

/// The start itself: a restart's end of its last program for [`In::Exit`],
/// else a take-back. Whether it had the jar.
fn starts(at: In, place: super::Place, socket: &Path, watch: Watch) -> bool {
    if at == In::Exit {
        return end_held(&place, socket, None, None, Some(&watch)).is_ok();
    }
    let mut spec = spec_for(Some(place), "ffff", None)
        .unwrap()
        .retaking(socket.to_path_buf(), None);
    spec.watch = Some(watch);
    matches!(
        take_back_or_look(&spec, (24, 80), Earlier::None),
        Ok(ControlFlow::Break(_))
    )
}

#[test]
fn a_start_nobody_wants_lets_go_of_a_jar_stopped_in_its_welcome() {
    gives_up(In::Welcome);
}

#[test]
fn a_start_nobody_wants_lets_go_of_a_jar_stopped_as_it_says_who_owns_it() {
    gives_up(In::Description);
}

#[test]
fn a_start_nobody_wants_lets_go_of_a_jar_stopped_in_its_snapshots() {
    gives_up(In::Snapshot);
}

#[test]
fn a_restart_nobody_wants_lets_go_of_a_jar_stopped_in_its_exit() {
    gives_up(In::Exit);
}
