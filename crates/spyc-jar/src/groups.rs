//! A process group a signal is to go to, looked at so that the signal never
//! goes to somebody else's.
//!
//! On Linux a terminal names the group in front of it even once that has gone,
//! until another is put there: its last member has ended, and the shell hasn't
//! taken the terminal back. The number is free by then, and can come round as
//! another group's. So a group is signalled only while it is one of its
//! terminal's session: its leader is in that session or, the leader gone, a
//! member is, since a number with a member is given to nobody else.
//!
//! A small window is left. Between that look and the signal, a few calls apart,
//! the group can go and its number come round, for which the machine must hand
//! out every other pid it has. And a number that came round as a group of the
//! same session is taken for the one in front.
//!
//! macOS's terminal lets go of a group as its last member goes, so nothing is
//! looked at there.

use std::os::fd::AsFd;

use rustix::process::Pid;

/// A process group, as a look at a terminal found it.
#[derive(Debug, Clone)]
pub struct Group {
    number: Pid,
    /// The terminal's session, by its leader's pid.
    #[cfg(target_os = "linux")]
    session: i32,
    /// Members it had, where its leader had gone; or those that held the
    /// terminal.
    #[cfg(target_os = "linux")]
    members: Vec<Pid>,
}

impl Group {
    /// The group in front of the terminal whose master is `tty`. Its members
    /// are read from `/proc` where its leader has gone, as the first program
    /// of a pipeline may have.
    pub fn in_front(tty: impl AsFd) -> Option<Self> {
        let mut front = Self::in_front_now(tty, None)?;
        front.look();
        Some(front)
    }

    /// The group in front now, with no file read: its members are those
    /// `looked` had, if that is the same group.
    #[cfg(target_os = "linux")]
    pub fn in_front_now(tty: impl AsFd, looked: Option<&Self>) -> Option<Self> {
        // The session first: with its leader's end the terminal lets go of
        // both, so a group read has its session.
        let session = crate::process::session_of_terminal(&tty)?;
        let number = rustix::termios::tcgetpgrp(&tty).ok()?;
        let looked = looked.filter(|l| l.number == number && l.session == session);
        Some(Self {
            number,
            session,
            members: looked.map_or_else(Vec::new, |l| l.members.clone()),
        })
    }

    #[cfg(not(target_os = "linux"))]
    pub fn in_front_now(tty: impl AsFd, _: Option<&Self>) -> Option<Self> {
        let number = rustix::termios::tcgetpgrp(&tty).ok()?;
        Some(Self { number })
    }

    /// Whether `group`, a number read before, is in front of `tty` and there.
    pub fn still_in_front(tty: impl AsFd, group: u32) -> bool {
        Self::in_front(tty).is_some_and(|front| {
            front.is_there() && u32::try_from(front.number.as_raw_nonzero().get()) == Ok(group)
        })
    }

    /// Its number, for a signal once [`Self::is_there`] has said yes.
    #[must_use]
    pub const fn number(&self) -> Pid {
        self.number
    }

    /// Whether it is there still, a group of its terminal's session, by its
    /// leader and the members it is known to have. Reads no file.
    #[cfg(target_os = "linux")]
    #[must_use]
    pub fn is_there(&self) -> bool {
        use crate::process::{group_of, session_of};
        let ours = |pid| session_of(pid) == Some(self.session);
        // 0 is a session of another pid namespace, which says nothing.
        self.session != 0
            && session_of(self.number).map_or_else(
                || {
                    (self.members.iter()).any(|m| {
                        ours(*m) && group_of(*m) == Some(self.number.as_raw_nonzero().get())
                    })
                },
                |session| session == self.session,
            )
    }

    #[cfg(not(target_os = "linux"))]
    #[must_use]
    pub const fn is_there(&self) -> bool {
        true
    }

    /// Whether it is there still, its members read again from `/proc` where
    /// those known don't say so.
    #[cfg(target_os = "linux")]
    pub fn look(&mut self) -> bool {
        if self.is_there() {
            return true;
        }
        let mut members = Vec::new();
        each_process(|_, pid, group, session| {
            if group == self.number && session == self.session {
                members.push(pid);
            }
        });
        self.members = members;
        self.is_there()
    }

    #[cfg(not(target_os = "linux"))]
    pub const fn look(&mut self) -> bool {
        true
    }

    /// The groups of `session` that hold the terminal `slave` open, each with
    /// the members that do.
    #[cfg(target_os = "linux")]
    #[must_use]
    pub fn holding(slave: &std::path::Path, session: i32) -> Vec<Self> {
        let mut groups: Vec<Self> = Vec::new();
        each_process(|dir, pid, number, its_session| {
            if its_session != session {
                return;
            }
            let holds = std::fs::read_dir(dir.join("fd")).is_ok_and(|fds| {
                fds.flatten()
                    .any(|fd| std::fs::read_link(fd.path()).is_ok_and(|p| p == slave))
            });
            if !holds {
                return;
            }
            if let Some(known) = groups.iter_mut().find(|g| g.number == number) {
                known.members.push(pid);
            } else {
                groups.push(Self {
                    number,
                    session,
                    members: vec![pid],
                });
            }
        });
        groups
    }
}

/// Show `see` each process `/proc` lists: its directory there, its pid, its
/// group and its session.
#[cfg(target_os = "linux")]
fn each_process(mut see: impl FnMut(&std::path::Path, Pid, Pid, i32)) {
    let Ok(procs) = std::fs::read_dir("/proc") else {
        return;
    };
    for entry in procs.flatten() {
        // A process's own directory, named by its pid.
        let Some(pid) = (entry.file_name().to_str())
            .and_then(|name| name.parse().ok())
            .and_then(Pid::from_raw)
        else {
            continue;
        };
        // Read from its `stat`, whose 0 for a kernel thread stays a number.
        let Some((group, session)) = std::fs::read_to_string(entry.path().join("stat"))
            .ok()
            .and_then(|stat| group_and_session(&stat))
        else {
            continue;
        };
        if let Some(group) = numbered(group) {
            see(&entry.path(), pid, group, session);
        }
    }
}

/// The group a `stat` line's number names: none for a kernel thread's 0, nor for
/// the -1 of a process that is just ending, which a `Pid` of a debug build
/// panics on.
#[cfg(target_os = "linux")]
const fn numbered(group: i32) -> Option<Pid> {
    if group > 0 {
        Pid::from_raw(group)
    } else {
        None
    }
}

/// A process's group and session from its `/proc/PID/stat` line, read after
/// the last `)`, since its name may hold any bytes.
#[cfg(target_os = "linux")]
fn group_and_session(stat: &str) -> Option<(i32, i32)> {
    let mut fields = stat.get(stat.rfind(')')? + 1..)?.split_whitespace();
    // State, parent, group, session.
    let group = fields.nth(2)?.parse().ok()?;
    let session = fields.next()?.parse().ok()?;
    Some((group, session))
}

#[cfg(test)]
#[cfg(target_os = "linux")]
mod tests {
    use std::io::Read as _;
    use std::os::unix::process::CommandExt as _;
    use std::process::{Child, Command, Stdio};

    use super::{Group, Pid, group_and_session, numbered};
    use crate::process::session_of;

    /// A process of the test's own, ended with it.
    struct Ends(Child);

    impl Drop for Ends {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// A program that leads a group of its own in this process's session.
    fn leads_a_group() -> (Ends, Pid) {
        let child = Command::new("cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .process_group(0)
            .spawn()
            .expect("start cat");
        let pid = Pid::from_child(&child);
        (Ends(child), pid)
    }

    fn own_session() -> i32 {
        session_of(rustix::process::getpid()).expect("this process's session")
    }

    fn group(number: Pid, session: i32) -> Group {
        Group {
            number,
            session,
            members: Vec::new(),
        }
    }

    /// The number of the group in front came round as that of a group in
    /// another session: it is signalled no more.
    #[test]
    fn a_number_that_is_a_strangers_by_now_is_not_the_group_in_front() {
        let (stranger, number) = leads_a_group();
        // A session is numbered by its leader, which this one doesn't lead.
        let terminals = number.as_raw_nonzero().get();
        assert_ne!(own_session(), terminals, "premise: another session");
        assert!(!group(number, terminals).look(), "a stranger's was taken");
        assert!(group(number, own_session()).look(), "its own session's");
        drop(stranger);
        assert!(!group(number, own_session()).look(), "it has gone");
    }

    /// The leader of a group can go before the rest of it, as a pipeline's
    /// first program does: the group is there while a member is.
    #[test]
    fn a_group_whose_leader_has_gone_is_there_while_a_member_is() {
        // Reads its input, held open here, until it is let go. A shell gives a
        // program in its background no input, so it is handed on as another.
        let mut leader = Command::new("sh")
            .args(["-c", "exec 3<&0; cat <&3 & exit 0"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .process_group(0)
            .spawn()
            .expect("start sh");
        let input = leader.stdin.take();
        let mut output = leader.stdout.take().expect("its output");
        let number = Pid::from_child(&leader);
        leader.wait().expect("reap the leader");
        let mut front = group(number, own_session());
        assert!(!front.is_there(), "premise: its leader has gone");
        assert!(front.look(), "a group with a member was taken for gone");
        assert!(front.is_there(), "by the member the look found");
        assert!(
            !group(number, number.as_raw_nonzero().get()).look(),
            "a stranger's whose leader has gone was taken"
        );
        drop(input);
        // Its output ends as the member does.
        let _ = output.read_to_end(&mut Vec::new());
    }

    /// A process's group and session come from its `stat` line, a kernel
    /// thread's 0s with them, never from a `getsid` whose 0 no `Pid` holds
    /// (a debug build panicked on one; CI's Linux runners list kernel
    /// threads in `/proc`). A name with spaces and parentheses is read past.
    #[test]
    fn a_stat_line_gives_its_group_and_session() {
        assert_eq!(
            group_and_session("2 (kthreadd) S 0 0 0 0 -1 2129984 0 0"),
            Some((0, 0))
        );
        assert_eq!(
            group_and_session("4242 (a (b) c) S 1 4242 4200 34816 4242 4194560"),
            Some((4242, 4200))
        );
        assert_eq!(group_and_session("4242 (no end"), None);
    }

    /// A process that is just ending reads as in group -1 and session -1.
    #[test]
    fn a_process_that_is_ending_is_in_no_group() {
        let ending = "4242 (sh) X 0 -1 -1 0 -1 4227084 0 0";
        assert_eq!(group_and_session(ending), Some((-1, -1)));
        assert_eq!(numbered(-1), None);
        assert_eq!(numbered(0), None);
        assert_eq!(numbered(4242), Pid::from_raw(4242));
    }
}
