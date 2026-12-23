//! A socket that refuses every connection, for the tests: what a killed jar
//! leaves at its path.
//!
//! It is bound and never listens, so it refuses whoever still holds its
//! descriptor. A listener bound and closed instead can answer for a moment
//! (#1959, #2065): a child another test's thread forks between the two holds
//! the listener until it execs.
//!
//! One copy for every test crate, behind the `test-support` feature, as
//! `patience` is.

use std::os::fd::OwnedFd;
use std::path::Path;

use rustix::net::{AddressFamily, SocketAddrUnix, SocketType};

/// Leave a socket at `path` that refuses every connection.
pub fn dead_socket(path: &Path) {
    drop(bound(path));
}

/// A socket bound at `path` that doesn't listen, until its holder has it
/// listen: a jar's between its `bind` and its `listen`.
pub fn bound(path: &Path) -> OwnedFd {
    // Close-on-exec, so a child started meanwhile doesn't keep the socket:
    // at once on Linux, straight after elsewhere, where rustix has no flag.
    #[cfg(target_os = "linux")]
    let socket = rustix::net::socket_with(
        AddressFamily::UNIX,
        SocketType::STREAM,
        rustix::net::SocketFlags::CLOEXEC,
        None,
    )
    .expect("a socket");
    #[cfg(not(target_os = "linux"))]
    let socket = {
        let socket =
            rustix::net::socket(AddressFamily::UNIX, SocketType::STREAM, None).expect("a socket");
        rustix::io::fcntl_setfd(&socket, rustix::io::FdFlags::CLOEXEC)
            .expect("the socket closed on exec");
        socket
    };
    let at = SocketAddrUnix::new(path).expect("a socket's path");
    rustix::net::bind(&socket, &at).expect("a socket bound at its path");
    socket
}
