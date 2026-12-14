//! A child process's input and output as files, never pipes, wherever a
//! reader waits for their end (slice A's finding, review 3.0 slice B). spyc
//! spawns from many threads, and Rust on macOS marks a pipe close-on-exec
//! only a moment after making it: a child another thread spawns in that
//! moment keeps the pipe's writer, and a reader waiting for the end waits as
//! long as that child lives. A file is close-on-exec from the first, nameless
//! from the first, and ends where its bytes do, whoever else holds it.

use std::fs::File;
use std::io::{self, Read, Seek, Write};

/// `bytes` as a nameless file at its start, to hand a child as its standard
/// input. `0600` (`state::private::nameless_file`) and nameless from the
/// first, so nothing else can open it: a jar's token can travel this way.
pub fn input(bytes: &[u8]) -> io::Result<File> {
    let mut file = crate::state::private::nameless_file()?;
    file.write_all(bytes)?;
    file.rewind()?;
    Ok(file)
}

/// A nameless file for a child to write to, and the same file to read it
/// back with [`written`] once the child has gone.
pub fn output() -> io::Result<(File, File)> {
    let file = crate::state::private::nameless_file()?;
    let theirs = file.try_clone()?;
    Ok((file, theirs))
}

/// What a child wrote to `file`, up to `cap` bytes.
pub fn written(file: &mut File, cap: u64) -> io::Result<Vec<u8>> {
    file.rewind()?;
    let mut bytes = Vec::new();
    file.take(cap).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// How many times [`retry_text_busy`] tries a start in all.
const TEXT_BUSY_TRIES: u32 = 50;
/// The pause between two tries: it paces them; the count ends them.
const TEXT_BUSY_PAUSE: std::time::Duration = std::time::Duration::from_millis(10);

/// Run `start`, and again while the OS refuses it with `ETXTBSY` ("Text file
/// busy"), [`TEXT_BUSY_TRIES`] times at most. Linux refuses to `exec` a
/// file any process holds open for writing, and a process another thread
/// forks while spyc writes a program it then runs (the jar store's copy) holds
/// it until that process execs or ends, a moment later (#1891). Any other
/// outcome is returned as it came, on the first try that gives it.
pub fn retry_text_busy<T>(mut start: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let busy = rustix::io::Errno::TXTBSY.raw_os_error();
    for _ in 1..TEXT_BUSY_TRIES {
        match start() {
            Err(e) if e.raw_os_error() == Some(busy) => std::thread::sleep(TEXT_BUSY_PAUSE),
            other => return other,
        }
    }
    start()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fork_lock::Fork;

    /// A child reads its input to the end and writes its output where spyc
    /// reads it back, while another process holds both files open: neither
    /// end waits on it.
    /// A start refused with `ETXTBSY` is tried again until it isn't, and
    /// any other refusal comes back at once.
    #[test]
    fn a_busy_start_is_tried_again_and_another_refusal_is_not() {
        let busy = rustix::io::Errno::TXTBSY.raw_os_error();
        let mut tries = 0;
        let started = retry_text_busy(|| {
            tries += 1;
            if tries < 3 {
                Err(io::Error::from_raw_os_error(busy))
            } else {
                Ok(tries)
            }
        });
        assert_eq!(started.unwrap(), 3);
        let mut tries = 0;
        let refused: io::Result<()> = retry_text_busy(|| {
            tries += 1;
            Err(io::Error::from(io::ErrorKind::NotFound))
        });
        assert_eq!(refused.unwrap_err().kind(), io::ErrorKind::NotFound);
        assert_eq!(tries, 1, "a refusal other than ETXTBSY is tried once");
        let mut tries = 0;
        let still: io::Result<()> = retry_text_busy(|| {
            tries += 1;
            Err(io::Error::from_raw_os_error(busy))
        });
        assert_eq!(still.unwrap_err().raw_os_error(), Some(busy));
        assert_eq!(tries, TEXT_BUSY_TRIES, "the count ends the tries");
    }

    /// A child's input and output files are `0600`, whatever the umask
    /// (`state::private_tests` runs it at each): a jar's token travels this
    /// way.
    #[test]
    fn a_childs_files_are_this_users_alone() {
        let given = input(b"x").unwrap();
        let (out, _theirs) = output().unwrap();
        for (what, file) in [("input", &given), ("output", &out)] {
            let mode = rustix::fs::fstat(file).unwrap().st_mode & 0o777;
            assert_eq!(mode, 0o600, "a child's {what} file is open to other users");
        }
    }

    #[test]
    fn a_childs_input_and_output_end_whoever_else_holds_them() {
        let given = input(b"in to out").unwrap();
        let (mut out, theirs) = output().unwrap();
        let holder = std::process::Command::new("/bin/sleep")
            .arg("600")
            .stdin(given.try_clone().unwrap())
            .stdout(theirs.try_clone().unwrap())
            .fork_spawn()
            .unwrap();
        let status = std::process::Command::new("/bin/cat")
            .stdin(given)
            .stdout(theirs)
            .fork_status()
            .unwrap();
        let mut holder = holder;
        let _ = holder.kill();
        let _ = holder.wait();
        assert!(status.success());
        assert_eq!(written(&mut out, 1 << 20).unwrap(), b"in to out");
    }
}
