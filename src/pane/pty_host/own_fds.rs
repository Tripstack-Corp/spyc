//! A forked child marks every descriptor above 2 close-on-exec before it runs
//! its program, on macOS: the editor and `$` (`app::proc`). macOS marks a new
//! pipe or socket close-on-exec only a moment after it is made, so a child
//! forked in that moment would hold it for its life.

/// What the child lists its descriptors in, made before the fork, since the
/// child may allocate nothing.
pub struct OwnFds {
    list: Vec<libc::proc_fdinfo>,
    bytes: i32,
    open_max: i32,
}

impl OwnFds {
    /// Room to list `fds` descriptors; a child with as many or more goes
    /// through every number it could hold instead, which takes longer.
    pub fn with_room_for(fds: usize) -> Self {
        let none = libc::proc_fdinfo {
            proc_fd: -1,
            proc_fdtype: 0,
        };
        let list = vec![none; fds];
        Self {
            bytes: i32::try_from(size_of_val(&list[..])).expect("a list of a few KB"),
            list,
            open_max: super::native::open_max(),
        }
    }

    /// Mark them, in the child: marked and not closed, since one is the pipe
    /// on which std reports a failed `exec`.
    pub fn close_on_exec(&mut self) {
        // SAFETY: called in the forked child before `exec`. `proc_pidinfo`
        // is a bare system call that writes at most `bytes` bytes, the size
        // of `list`, and `fcntl` is on POSIX's async-signal-safe list; both
        // only look at or mark this process's own descriptors.
        unsafe {
            let listed = libc::proc_pidinfo(
                libc::getpid(),
                libc::PROC_PIDLISTFDS,
                0,
                self.list.as_mut_ptr().cast(),
                self.bytes,
            );
            // A full list may be a cut one.
            if listed <= 0 || listed >= self.bytes {
                for fd in 3..self.open_max {
                    libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
                }
                return;
            }
            let listed = listed.unsigned_abs() as usize / size_of::<libc::proc_fdinfo>();
            for fd in self.list.iter().take(listed).map(|fd| fd.proc_fd) {
                if fd > 2 {
                    libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::OwnFds;
    use crate::fork_lock::Fork;
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;

    /// A child marks them all whether it has room to list them or not.
    #[test]
    fn a_child_marks_what_it_holds_listed_or_not() {
        for room in [4096, 1] {
            let null = std::fs::File::open("/dev/null").unwrap();
            let held = [null.try_clone().unwrap(), null];
            for file in &held {
                rustix::io::fcntl_setfd(file, rustix::io::FdFlags::empty()).unwrap();
            }
            let check =
                crate::test_programs::says_which_it_holds(held.each_ref().map(AsRawFd::as_raw_fd));
            let mut own = OwnFds::with_room_for(room);
            let mut cmd = std::process::Command::new("/bin/sh");
            cmd.args(["-c", &check]);
            // SAFETY: `close_on_exec` is made for a forked child before
            // `exec`, and touches nothing but its own copy of `own`.
            unsafe {
                cmd.pre_exec(move || {
                    own.close_on_exec();
                    Ok(())
                });
            }
            let out = cmd.fork_output().unwrap();
            let said = String::from_utf8_lossy_owned(out.stdout);
            assert_eq!(said, "checked\n", "room for {room}");
        }
    }
}
