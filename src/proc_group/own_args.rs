//! The arguments of one macOS process, asked for that process alone. `sysinfo`
//! lists every process first, whichever is asked for: too much for a look on the
//! loop's own thread, as each paste makes (`pane::silent_shell`).

/// The most a process's arguments and environment take: macOS's `ARG_MAX`.
const MOST: usize = 1 << 20;

/// What `pid` was started with, its name first; `None` when no process has it, it
/// is another user's or it can't be read.
pub fn args_of(pid: u32) -> Option<Vec<String>> {
    let mut asked = [
        libc::CTL_KERN,
        libc::KERN_PROCARGS2,
        i32::try_from(pid).ok()?,
    ];
    let mut buf = vec![0u8; MOST];
    let mut len = buf.len();
    // SAFETY: `asked` holds the 3 numbers it is said to; `buf` is writable for
    // `len` bytes; `&raw mut len` points at a live, initialized `usize` nothing
    // else borrows during the call, which sysctl reads as the room in `buf` and
    // sets to the bytes it wrote; the new value is null with length 0, so nothing
    // is set.
    let rc = unsafe {
        libc::sysctl(
            asked.as_mut_ptr(),
            3,
            buf.as_mut_ptr().cast(),
            &raw mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 {
        return None;
    }
    parse(buf.get(..len)?)
}

/// The arguments in what `KERN_PROCARGS2` gives: how many there are, the file
/// run, NULs up to a boundary, then each argument and variable with a NUL behind.
fn parse(told: &[u8]) -> Option<Vec<String>> {
    let (count, rest) = told.split_first_chunk::<4>()?;
    let count = usize::try_from(i32::from_ne_bytes(*count)).ok()?;
    let rest = &rest[rest.iter().position(|b| *b == 0)?..];
    let rest = &rest[rest.iter().position(|b| *b != 0)?..];
    let args: Vec<String> = rest
        .split(|b| *b == 0)
        .take(count)
        .map(|arg| String::from_utf8_lossy(arg).into_owned())
        .collect();
    (args.len() == count).then_some(args)
}

#[cfg(test)]
mod tests {
    use super::{args_of, parse};
    use crate::fork_lock::Fork;

    #[test]
    fn a_process_is_read_with_every_argument() {
        let mut child = std::process::Command::new("/bin/bash")
            .args(["-c", "read x; true", "", "two words", "é"])
            .stdin(std::process::Stdio::piped())
            .fork_spawn()
            .expect("the program starts");
        let args = args_of(child.id());
        drop(child.stdin.take());
        child.wait().expect("it ends");
        let given = ["/bin/bash", "-c", "read x; true", "", "two words", "é"];
        assert_eq!(args.expect("its arguments"), given);
        assert_eq!(args_of(u32::MAX), None, "nobody");
    }

    #[test]
    fn what_was_told_in_part_is_not_read() {
        let told = |count: i32, rest: &[u8]| [&count.to_ne_bytes()[..], rest].concat();
        let whole = told(2, b"/bin/sh\0\0\0sh\0-l\0HOME=/\0");
        assert_eq!(parse(&whole).expect("read"), ["sh", "-l"]);
        for part in [
            told(2, b""),
            told(2, b"/bin/sh"),
            told(2, b"/bin/sh\0\0"),
            told(2, b"/bin/sh\0\0sh"),
            told(-1, b"/bin/sh\0\0sh\0"),
            vec![1, 0],
        ] {
            assert_eq!(parse(&part), None, "{part:?}");
        }
    }
}
