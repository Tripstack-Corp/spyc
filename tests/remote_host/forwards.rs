//! The user's own port forwards stay the user's: a host whose entry in
//! the user's ssh configuration forwards ports is connected whether or not
//! those ports are taken, and spyc's master takes none of them.

use std::net::TcpListener;
use std::path::Path;

use super::{Far, connect_bounded, holds_this_build, with_config};

/// A port on `127.0.0.1` held by the test, as the user's own session to
/// the host holds its forwards.
fn taken() -> (TcpListener, u16) {
    let held = TcpListener::bind("127.0.0.1:0").expect("a port to hold");
    let port = held.local_addr().expect("its address").port();
    (held, port)
}

/// A port on `127.0.0.1` that was free a moment ago.
fn free() -> u16 {
    taken().1
}

/// A host whose entry in the user's ssh configuration forwards ports
/// already taken, a `LocalForward`, a `DynamicForward` and a
/// `RemoteForward`, as while the user's own session to it holds them:
/// spyc's connection asks for none of them, so it connects and readies the
/// host.
#[test]
fn a_host_whose_ssh_config_forwards_ports_already_taken_is_readied() {
    let (_local, local) = taken();
    let (_dynamic, dynamic) = taken();
    let (_remote, remote) = taken();
    let Some(mut far) = Far::start() else { return };
    let sshd = far.host.port();
    with_config(
        &mut far,
        &format!(
            "  LocalForward 127.0.0.1:{local} 127.0.0.1:{sshd}\n  \
             DynamicForward 127.0.0.1:{dynamic}\n  \
             RemoteForward 127.0.0.1:{remote} 127.0.0.1:{sshd}\n"
        ),
    );
    let ready =
        connect_bounded(&far).unwrap_or_else(|f| panic!("connect: {f}\n{}", far.host.said()));
    assert!(ready.pushed, "{ready:?}");
    assert!(
        holds_this_build(Path::new(&ready.entry)),
        "this build in {}",
        ready.entry
    );
}

/// The same forwards on ports that are free: spyc's master holds none of
/// them once the host is readied, so the user's own session still can.
#[test]
fn a_host_whose_ssh_config_forwards_free_ports_leaves_them_free() {
    let (local, dynamic) = (free(), free());
    let Some(mut far) = Far::start() else { return };
    let sshd = far.host.port();
    with_config(
        &mut far,
        &format!(
            "  LocalForward 127.0.0.1:{local} 127.0.0.1:{sshd}\n  \
             DynamicForward 127.0.0.1:{dynamic}\n"
        ),
    );
    let ready =
        connect_bounded(&far).unwrap_or_else(|f| panic!("connect: {f}\n{}", far.host.said()));
    assert!(ready.pushed, "{ready:?}");
    for port in [local, dynamic] {
        let bound = TcpListener::bind(("127.0.0.1", port));
        assert!(
            bound.is_ok(),
            "spyc's connection holds the user's forward on {port}: {bound:?}"
        );
    }
}
