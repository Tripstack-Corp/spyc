//! spyc's own directory on a remote host, for the sockets its tabs' agents
//! there reach it by (#2182, `pane::jar::remote::tools`).
//!
//! sshd leaves the file of a forwarded socket where it is when the connection
//! goes, so a script on the far side keeps the directory: it makes it, `0700`,
//! says so, reads what spyc never sends, and takes the directory away when that
//! ends. It ends with the master, with the link and with spyc, a killed one
//! included, as each closes the far script's standard input. Until the host
//! notices that a link has gone, the sockets there lead nowhere.
//!
//! One script serves a host's tabs: it holds one of the sessions sshd allows a
//! connection (`MaxSessions`). A host that allows no second one gets no
//! directory, as nothing else could be run there beside it.

use std::io::Read as _;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::{Child, Stdio};
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use super::bootstrap::{CHECK_DIR, word};
use super::ssh::{Hosts, Link, Master};
use super::{Failure, Ready};

/// How long the far side has to make the directory.
const MADE_WITHIN: Duration = Duration::from_secs(20);
/// The most of the far side's answer read.
const ANSWER_MOST: usize = 64 * 1024;
/// How often the wait for the directory looks whether the script's `ssh` has
/// ended.
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// What the script says once the directory is there.
const MADE: &str = "spyc-tools-ready";

/// The directory, while its script runs.
pub(super) struct ToolsDir {
    path: String,
    script: Child,
    /// The script's standard input and output, by `ssh`: shut down, it ends,
    /// whoever else holds a copy.
    held: UnixStream,
}

/// The script that makes `dir` in spyc's runtime directory `runtime` there and
/// takes it away once its standard input ends.
fn keeping(runtime: &str, dir: &str) -> String {
    format!(
        "u=$(id -u) || exit 3; x=; {CHECK_DIR}; umask 077; r=\"{runtime}\"; d=\"{dir}\"; \
         mkdir -p \"$r\" || {{ echo \"$r can not be made\"; exit 7; }}; ck \"$r\"; \
         test -z \"$x\" || {{ echo \"others can write $r\"; exit 7; }}; \
         trap \"exit 0\" HUP INT TERM PIPE; mkdir \"$d\" || {{ echo \"$d can not be made\"; exit 7; }}; \
         trap \"rm -rf \\\"$d\\\"\" EXIT; echo {MADE}; cat > /dev/null"
    )
}

impl ToolsDir {
    /// Have the host behind `link` keep a directory named `name`.
    fn open(link: &Link, at: &Ready, name: &str) -> Result<Self, Failure> {
        let path = format!("{}/{name}", at.runtime.trim_end_matches('/'));
        word(&path)?;
        let other = |e: std::io::Error| Failure::Other(format!("a socket for ssh: {e}"));
        let (held, theirs) = UnixStream::pair().map_err(other)?;
        let said = held.try_clone().map_err(other)?;
        let input = theirs.try_clone().map_err(other)?;
        let mut command = link
            .script_command(&keeping(&at.runtime, &path))
            .map_err(Failure::Other)?;
        command
            .stdin(Stdio::from(OwnedFd::from(input)))
            .stdout(Stdio::from(OwnedFd::from(theirs)))
            .stderr(Stdio::null());
        let script = crate::fork_lock::forking(|| command.spawn())
            .map_err(|e| Failure::Other(format!("run {}: {e}", link.program.display())))?;
        drop(command);
        let mut dir = Self { path, script, held };
        made(said, MADE_WITHIN, || {
            !matches!(dir.script.try_wait(), Ok(None))
        })?;
        // Dropped when this fails, the one session is free again.
        link.run_script("true", b"", "looking for a second session")
            .map_err(super::ssh::Unrun::into_failure)?;
        Ok(dir)
    }

    /// Its path, while the script runs.
    fn kept(&mut self) -> Option<String> {
        matches!(self.script.try_wait(), Ok(None)).then(|| self.path.clone())
    }
}

/// Wait for the far script to say that its directory is there, `within` at
/// most. The clock is looked at between bytes, as the host sends them when it
/// likes, and `ended` says that nothing more can come.
fn made(
    mut said: UnixStream,
    within: Duration,
    mut ended: impl FnMut() -> bool,
) -> Result<(), Failure> {
    let until = Instant::now() + within;
    let (mut last, mut line) = (String::new(), Vec::new());
    let lost = |said: String| Err(Failure::Lost { step: MAKING, said });
    for _ in 0..ANSWER_MOST {
        while !readable(&said, Duration::ZERO) {
            // Asked before the look, so what it said first is still read.
            let over = ended();
            let left = until.saturating_duration_since(Instant::now());
            let wait = if over {
                Duration::ZERO
            } else {
                left.min(LOOK_EVERY)
            };
            if !readable(&said, wait) && (over || left.is_zero()) {
                return lost(last);
            }
        }
        let mut byte = [0];
        if Instant::now() >= until || !matches!(said.read(&mut byte), Ok(1..)) {
            return lost(last);
        }
        if byte != *b"\n" {
            line.push(byte[0]);
            continue;
        }
        let whole = String::from_utf8_lossy(&line).trim().to_string();
        if whole == MADE {
            return Ok(());
        }
        last = whole;
        line.clear();
    }
    lost(last)
}

/// Whether `said` has a byte, or its end, to read within `wait`.
fn readable(said: &UnixStream, wait: Duration) -> bool {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let wait = Timespec {
        tv_sec: i64::try_from(wait.as_secs()).unwrap_or(i64::MAX),
        tv_nsec: wait.subsec_nanos().into(),
    };
    poll(&mut [PollFd::new(said, PollFlags::IN)], Some(&wait)).is_ok_and(|n| n > 0)
}

const MAKING: &str = "making a directory for spyc's tools";

impl Drop for ToolsDir {
    /// End the script's `ssh`, this process's unreaped child: the far side
    /// sees its input end.
    fn drop(&mut self) {
        let _ = self.script.kill();
        let _ = self.script.wait();
        let _ = self.held.shutdown(std::net::Shutdown::Both);
    }
}

impl Hosts {
    /// The directory on host `name`, reached by `link`, for spyc's tools: the
    /// one there is, else one made now and named `new`.
    pub fn tools_dir(
        &self,
        name: &str,
        link: &Link,
        at: &Ready,
        new: &str,
    ) -> Result<String, Failure> {
        let gone = || Failure::Lost {
            step: MAKING,
            said: String::new(),
        };
        let master = self.running(name).ok_or_else(gone)?;
        if let Some(path) = master.tools_dir() {
            return Ok(path);
        }
        // Made with no lock held: the loop takes it to end the master.
        let made = ToolsDir::open(link, at, new)?;
        let path = master.keep_tools(made);
        if !master.alive() {
            master.end_tools();
            return Err(gone());
        }
        Ok(path)
    }

    /// The directory there is on host `name` now, with nothing asked of it.
    pub fn tools_dir_now(&self, name: &str) -> Option<String> {
        self.running(name)?.tools_dir()
    }

    fn running(&self, name: &str) -> Option<Arc<Master>> {
        let masters = self.masters.lock().unwrap_or_else(PoisonError::into_inner);
        masters.get(name).filter(|m| m.alive()).cloned()
    }
}

impl Master {
    /// The directory its script keeps, while that runs.
    fn tools_dir(&self) -> Option<String> {
        let mut tools = self.tools.lock().unwrap_or_else(PoisonError::into_inner);
        tools.as_mut()?.kept()
    }

    /// Keep `made`, unless another start's came first: the one kept.
    fn keep_tools(&self, made: ToolsDir) -> String {
        let mut tools = self.tools.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(first) = tools.as_mut().and_then(ToolsDir::kept) {
            return first;
        }
        let path = made.path.clone();
        let was = tools.replace(made);
        drop(tools);
        drop(was);
        path
    }

    /// End the script that keeps the directory there.
    pub(super) fn end_tools(&self) {
        let mut tools = self.tools.lock().unwrap_or_else(PoisonError::into_inner);
        let kept = tools.take();
        drop(tools);
        drop(kept);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The wait for the directory ends in its time, whatever comes meanwhile:
    /// a host that sends a byte at a time and no line doesn't draw it out.
    #[test]
    fn a_host_that_dribbles_is_given_up() {
        use std::io::Write as _;
        let (said, mut host) = UnixStream::pair().unwrap();
        let dribble = std::thread::spawn(move || {
            // Bytes enough for the wait to be seen to outlast its time.
            for _ in 0..500 {
                if host.write_all(b"x").is_err() {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            false
        });
        assert!(made(said, Duration::from_millis(50), || false).is_err());
        assert!(dribble.join().unwrap(), "it waited for the last byte");
    }

    /// The script goes inside single quotes, so holds none.
    #[test]
    fn the_keeping_script_holds_no_quote() {
        assert!(!keeping("/run/user/1/spyc", "/run/user/1/spyc/m1").contains('\''));
    }
}
