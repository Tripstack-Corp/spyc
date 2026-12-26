//! The control sockets of spyc's masters, one for each host of each spyc, in
//! `<runtime>/spyc/ssh`.

use std::path::Path;

use super::Failure;

/// The name of host `name`'s control socket in the spyc of `pid`: the
/// first 8 bytes of the SHA-256 of the name's bytes then the pid's 4 bytes,
/// little-endian, in hex.
pub(super) fn name(name: &str, pid: u32) -> String {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest([name.as_bytes(), pid.to_le_bytes().as_slice()].concat());
    hash.iter().take(8).fold(String::new(), |mut s, b| {
        use std::fmt::Write as _;
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// What `ssh` puts after a socket's name while it makes it: a dot and 16
/// characters.
const WHILE_MADE: usize = 17;

/// Refused when `control` is too long a path for `ssh` to make its socket at.
pub(super) fn fits(control: &Path) -> Result<(), Failure> {
    let mut made = control.as_os_str().to_owned();
    made.push("x".repeat(WHILE_MADE));
    if std::os::unix::net::SocketAddr::from_pathname(&made).is_ok() {
        return Ok(());
    }
    let dir = control.parent().unwrap_or(control);
    Err(Failure::Other(format!(
        "{}, where spyc keeps its ssh connections, is too long a path for one: set a shorter \
         XDG_RUNTIME_DIR or TMPDIR here",
        dir.display()
    )))
}
