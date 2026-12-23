//! Connections a test makes by hand to a jar it has just started.

use super::*;

/// A connection to the jar at `socket`, made once the jar listens: until
/// then the socket's path is there and a connection is refused. Any other
/// failure is the test's to see, and so is a jar that has gone, whose lock is
/// free: a jar still starting holds it before its socket has a path.
pub fn connected(socket: &std::path::Path) -> UnixStream {
    connected_telling(socket, || {})
}

/// [`connected`], telling `refused` of each connection refused.
fn connected_telling(socket: &std::path::Path, mut refused: impl FnMut()) -> UnixStream {
    let mut patience = Patience::new("the jar to listen at its socket");
    loop {
        match UnixStream::connect(socket) {
            Ok(connection) => return connection,
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => refused(),
            Err(e) => panic!("connect: {e}"),
        }
        assert_ne!(
            spyc_jar::lock::state(socket),
            spyc_jar::lock::LockState::Free,
            "the jar went before it took a connection"
        );
        patience.tick(String::new);
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A jar's socket has its path from its `bind`, a moment before the jar
/// listens (#1971, #2059): a connection made in between is refused, and the
/// jar takes the test's connection once it listens.
#[test]
fn a_raw_connection_waits_for_a_socket_not_yet_listening() {
    let dir = socket_dir();
    let socket = dir.path().join("j.sock");
    let bound = spyc_jar::dead_socket::bound(&socket);
    let (tx, refusals) = std::sync::mpsc::channel();
    let connecting = std::thread::spawn(move || {
        connected_telling(&socket, move || {
            let _ = tx.send(());
        })
    });
    received(&refusals, "the first connection refused");
    rustix::net::listen(&bound, 8).expect("listen");
    connecting
        .join()
        .expect("the test's connection gave up before the jar listened");
}
