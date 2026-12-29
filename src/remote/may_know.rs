//! The options an `ssh` may not know, asked of it before a host's master starts.
//!
//! An `ssh` ends at once on an option it doesn't know, so one of these given
//! blindly would keep a host out of reach: [`FOREGROUND`] before OpenSSH 8.7,
//! [`COMPRESSION`] in an `ssh` built without zlib.

use std::process::Stdio;

use super::ssh::{FOREGROUND, Ssh};

/// What asks the host to compress the connection, both ways. A host that
/// won't is connected all the same: ssh offers it no compression as well.
///
/// Given to the master alone, as the helpers and the forwards go through its
/// connection. ssh keeps the first value it is given, so it holds over a
/// `Compression no` in the user's configuration.
pub const COMPRESSION: [&str; 2] = ["-o", "Compression=yes"];

/// Those of the options that spyc gives a host's `ssh`: each whole, or empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MayKnow {
    /// [`FOREGROUND`], for the master and every `ssh` through it.
    pub foreground: &'static [&'static str],
    /// [`COMPRESSION`], for the master.
    pub compression: &'static [&'static str],
}

impl MayKnow {
    /// What `ssh` knows of the options spyc wants for it. The compression is
    /// left out unasked where the user turned it off ([`Ssh::compression`]):
    /// the user's own configuration then decides.
    pub fn of(ssh: &Ssh) -> Self {
        let compression: &[&str] = if ssh.compression { &COMPRESSION } else { &[] };
        let all = Self {
            foreground: &FOREGROUND,
            compression,
        };
        if knows(ssh, &[all.foreground, all.compression].concat()) {
            return all;
        }
        let known = |options: &'static [&'static str]| {
            let known = !options.is_empty() && knows(ssh, options);
            if known { options } else { &[] }
        };
        Self {
            foreground: known(all.foreground),
            compression: known(all.compression),
        }
    }
}

/// Whether `ssh` knows all of `options`. ssh itself says, not its version: it
/// reads its options in order, so `-V` is reached, and ends well, only past
/// options it knows. It connects to nothing.
fn knows(ssh: &Ssh, options: &[&str]) -> bool {
    let mut command = ssh.base_command();
    command
        .args(options)
        .arg("-V")
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    crate::fork_lock::forking(|| command.spawn())
        .and_then(|mut c| c.wait())
        .is_ok_and(|s| s.code() == Some(0))
}
