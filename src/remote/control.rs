//! The control sockets of spyc's masters, one for each host of each spyc, in
//! `<runtime>/spyc/ssh`, and the end of what a killed spyc left there.
//!
//! A socket's name says whose it is ([`name`]). A spyc ended by `SIGKILL` ends no
//! master, so the next one to make a connection asks each master whose spyc has
//! gone to exit ([`end_left`]): over its own socket, in a directory that is this
//! user's alone, and never by a pid. A spyc has gone when nothing has its pid.
//! That is only known on its own process table, which the name says too, so a
//! container's that shares the directory is left, as is a socket named by an
//! older spyc.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::ssh::{Ssh, exit_command};
use super::{Failure, own_session};
use crate::proc_group::table;
use crate::running::{Signalable, signalable, spyc_has_ended};

/// The name of host `host`'s control socket in the spyc of `pid`: 4 hex digits of
/// the hash of its process table, 6 of the pid and 8 of the host's hash.
pub(super) fn name(host: &str, pid: u32) -> String {
    format!(
        "{}{pid:06x}{}",
        this_table(),
        &crate::pane::jar::place::short_name(host)[..8]
    )
}

/// The first 4 hex digits of the hash of this process table.
fn this_table() -> String {
    let here = table::here();
    let named = format!("{:?} {:?}", here.boot, here.pid_ns);
    crate::pane::jar::place::short_name(&named)[..4].to_string()
}

/// The pid of the spyc a socket called `name` was, on this process table;
/// `None` for any other.
fn spyc_of(name: &str) -> Option<u32> {
    let digits = name.len() == 18 && name.bytes().all(|b| b.is_ascii_hexdigit());
    if !digits || !table::here().recorded() || !name.starts_with(&this_table()) {
        return None;
    }
    u32::from_str_radix(&name[4..10], 16).ok()
}

fn has_gone(spyc: u32) -> bool {
    signalable(spyc) == Signalable::NoSuchProcess || spyc_has_ended(spyc)
}

/// End each master in `ssh`'s directory whose spyc has gone, on a thread: the
/// connection being made waits for none.
pub(super) fn end_left(ssh: &Ssh) {
    let ssh = ssh.clone();
    let spawned = std::thread::Builder::new()
        .name("ssh-left".into())
        .spawn(move || {
            let Ok(sockets) = std::fs::read_dir(&ssh.control_dir) else {
                return;
            };
            for socket in sockets.flatten() {
                let name = socket.file_name();
                if name.to_str().and_then(spyc_of).is_some_and(has_gone) {
                    end_at(&socket.path(), exit_command(&ssh, &socket.path()));
                }
            }
        });
    if let Err(e) = spawned {
        crate::spyc_debug!("the masters a killed spyc left aren't looked for: {e}");
    }
}

/// How long `ssh` has to ask a master to exit.
const EXIT_WAIT: Duration = Duration::from_secs(5);

/// Ask the master at `socket` to exit by `command`. The socket of one that has
/// gone is removed.
fn end_at(socket: &Path, mut command: Command) {
    command.stdout(Stdio::null()).stderr(Stdio::null());
    let Ok(mut asking) = crate::fork_lock::forking(|| command.spawn()) else {
        return;
    };
    let until = Instant::now() + EXIT_WAIT;
    while matches!(asking.try_wait(), Ok(None)) {
        if Instant::now() >= until {
            // A master that answers nothing is left as it is.
            let _ = asking.kill();
            let _ = asking.wait();
            return;
        }
        std::thread::sleep(own_session::END_POLL);
    }
    let refused = std::os::unix::net::UnixStream::connect(socket)
        .is_err_and(|e| e.kind() == std::io::ErrorKind::ConnectionRefused);
    if refused {
        let _ = crate::state::private::remove(socket);
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A socket is told for this machine's spyc of that pid, and nothing else in
    /// the directory is: another table's, an older spyc's, one still being made.
    #[test]
    fn a_sockets_name_says_whose_it_is() {
        for pid in [1, 1234, 4_194_304] {
            let own = name("far", pid);
            assert_eq!(own.len(), 18, "{own}");
            assert_eq!(spyc_of(&own), Some(pid), "{own}");
            let other = if own.starts_with('0') { "1" } else { "0" };
            assert_eq!(spyc_of(&format!("{other}{}", &own[1..])), None);
            assert_eq!(spyc_of(&own[..16]), None);
            assert_eq!(spyc_of(&format!("{own}.0123456789abcdef")), None);
        }
        assert_ne!(name("a", 1), name("b", 1));
        assert!(!has_gone(std::process::id()));
    }
}
