//! A program's signals: through its jar when it runs in one, else to its
//! process group, never to a number spyc has reaped.

#[allow(clippy::wildcard_imports)]
use super::*;

impl PtyHost {
    /// Signal the program's process group, led by `pid`: through its jar
    /// when it runs in one, which knows whether that pid is still its
    /// program's.
    #[cfg(unix)]
    pub(super) fn signal_group(&mut self, signal: JarSignal) {
        // SPYC-TRAP(jar-signals-through-the-jar): never `pid` for a jarred
        // program; after its exit the pid may be anyone's.
        if let Some(jar) = &self.jar {
            let _ = jar.send(signal);
            return;
        }
        let _ = self.kill_own_group(local_signal(signal));
    }

    /// `kill(-pid)` for the program spyc started, its own child. A program
    /// just started may not have reached `pty_child`'s `setsid` yet and has
    /// no group of its own, so it takes the signal itself, but only while
    /// `try_wait` says spyc hasn't reaped it: a reaped pid may be anyone's
    /// (refuter round 2, R2-1).
    #[cfg(unix)]
    pub(super) fn kill_own_group(&mut self, sig: rustix::process::Signal) -> anyhow::Result<()> {
        let pid = self
            .child
            .process_id()
            .ok_or_else(|| anyhow::anyhow!("no process to signal"))?;
        let rpid = i32::try_from(pid)
            .ok()
            .and_then(rustix::process::Pid::from_raw)
            .ok_or_else(|| anyhow::anyhow!("no process group {pid}"))?;
        match rustix::process::kill_process_group(rpid, sig) {
            // SPYC-TRAP(pty-child-before-setsid): unreaped, so the pid is
            // still the program's.
            Err(rustix::io::Errno::SRCH) if self.unreaped() => {
                rustix::process::kill_process(rpid, sig)
            }
            sent => sent,
        }
        .map_err(|e| anyhow::anyhow!("signal process group {pid}: {e}"))
    }

    /// Whether the program is still spyc's unreaped child. A status
    /// `try_wait` finds now is kept for the drain, which reads it there.
    #[cfg(unix)]
    pub(super) fn unreaped(&mut self) -> bool {
        if self.exit_status.is_some() {
            return false;
        }
        match self.child.try_wait() {
            Ok(None) => true,
            Ok(Some(status)) => {
                self.exit_status = Some(status);
                false
            }
            Err(_) => false,
        }
    }

    /// Signal the program's process group, as `:pause`, `:resume` and a
    /// task's `^C` do: through its jar when it runs in one.
    #[cfg(unix)]
    pub fn signal(&mut self, signal: JarSignal) -> anyhow::Result<()> {
        if let Some(jar) = &self.jar {
            return Ok(jar.send(signal)?);
        }
        self.kill_own_group(local_signal(signal))
    }

    /// Signal the job in the PTY's foreground, as a capture's `^C` and `^\\`
    /// do: locally that group (`tcgetpgrp`), else the program's. A jarred
    /// program's jar is asked, and it reads the foreground group from the PTY
    /// it holds: an interrupt goes to that group, a kill to it and to the
    /// program's (`spyc_jar`'s `life::deliver`). No number the jar reported is
    /// signalled.
    #[cfg(unix)]
    pub fn signal_foreground(&mut self, signal: JarSignal) -> anyhow::Result<()> {
        if let Some(jar) = &self.jar {
            return Ok(jar.send(signal)?);
        }
        // A `tcgetpgrp` number is a group or nothing: never a process.
        match self.foreground_pgrp() {
            Some(pgrp) => kill_group_checked(pgrp, local_signal(signal)),
            None => self.kill_own_group(local_signal(signal)),
        }
    }

    /// `^z`: stop the program's job with `SIGSTOP`, or continue it. Locally
    /// that is the PTY's foreground group, the one a real `^z` signals; a
    /// jarred program's jar signals its program's group.
    #[cfg(unix)]
    pub fn suspend(&self, resume: bool) -> anyhow::Result<()> {
        if let Some(jar) = &self.jar {
            return Ok(jar.send(if resume {
                JarSignal::Continue
            } else {
                JarSignal::Stop
            })?);
        }
        let pgrp = self
            .foreground_pgrp()
            .or_else(|| self.process_id())
            .and_then(|p| rustix::process::Pid::from_raw(i32::try_from(p).ok()?))
            .ok_or_else(|| anyhow::anyhow!("no process group to signal"))?;
        let sig = if resume {
            rustix::process::Signal::CONT
        } else {
            rustix::process::Signal::STOP
        };
        rustix::process::kill_process_group(pgrp, sig)?;
        Ok(())
    }

    /// Whether the program runs in a jar.
    pub const fn jarred(&self) -> bool {
        self.jar.is_some()
    }
}
