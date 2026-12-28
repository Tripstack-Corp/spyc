//! Reading one file on a remote host (#2182), through the host's connection.
//!
//! The host is taken for hostile. The paths asked about go to a fixed script
//! on its standard input, one a line, so no shell there reads a name as
//! anything but a name, and each begins with `/`, so no program there reads
//! one as an option. The answer is a number, which picks one of the paths
//! asked about, a letter for what is there and then the file's bytes: a host
//! can lie about a file's content but can't have spyc show another path. A
//! wait ends at its time limit, at more bytes than were asked for or as soon
//! as nobody wants it, and its `ssh` with it.
//!
//! All of it blocks, so it runs on a worker.

use std::fs::File;
use std::path::Path;
use std::sync::Weak;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};

use super::Link;
use super::ssh::{ANSWER, last_line};

/// The most of a file that is read.
pub const MOST: u64 = crate::fs::ops::MAX_PAGER_BYTES;

/// How long a host may take to say what is at a path and send it.
pub const READ_WAIT: Duration = Duration::from_secs(30);

/// How long it may take to say only what is there.
pub const LOOK_WAIT: Duration = Duration::from_secs(5);

/// How often a wait looks whether it is over.
const LOOK_AGAIN: Duration = Duration::from_millis(20);

/// What a login there may print around the answer.
const NOISE: u64 = 64 * 1024;

/// The most paths one question holds.
pub const MOST_PATHS: usize = 1000;

/// The longest path asked about.
const LONGEST: usize = 4096;

/// What a host has at the first of the paths asked about that is there: its
/// place among them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// A file, and its first bytes if they were asked for.
    File {
        at: usize,
        bytes: Vec<u8>,
        /// The file goes on past them.
        more: bool,
    },
    Folder(usize),
    /// A device, a pipe or a socket.
    Other(usize),
    BrokenLink(usize),
    /// A file the user there may not read.
    Unreadable(usize),
    Nothing,
}

/// Whether to have the file's bytes too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    WhatIsThere,
    Bytes,
}

impl Ask {
    const fn wait(self) -> Duration {
        match self {
            Self::WhatIsThere => LOOK_WAIT,
            Self::Bytes => READ_WAIT,
        }
    }

    const fn most(self) -> u64 {
        match self {
            Self::WhatIsThere => 0,
            Self::Bytes => MOST,
        }
    }
}

/// Whether `path` can be asked about and shown: whole, and with nothing in it
/// that ends a line or doesn't show, by which it would read as another.
pub fn askable(path: &Path) -> bool {
    path.is_absolute()
        && path.as_os_str().len() <= LONGEST
        && path
            .to_str()
            .is_some_and(|text| !text.chars().any(super::bootstrap::unshown))
}

/// The script that reads paths and answers of the first that is a file it can
/// read, else of the first that is there at all.
///
/// It holds no single quote, backslash, `!` or line end, as the far user's own
/// shell reads it first. `head` ends at the limit however the file grows.
fn script(ask: Ask) -> String {
    let read = match ask {
        Ask::WhatIsThere => "exit 0".to_string(),
        // One byte more than is kept tells that there are more.
        Ask::Bytes => format!("exec head -c {} < \"$p\"", MOST + 1),
    };
    format!(
        "n=0; at=0; k=n; while IFS= read -r p; do n=$((n+1)); \
         if [ -f \"$p\" ] && [ -r \"$p\" ]; then echo \"$n f\"; {read}; fi; \
         if [ $at = 0 ]; then \
         if [ -d \"$p\" ]; then k=d; \
         elif [ -f \"$p\" ]; then k=u; \
         elif [ -e \"$p\" ]; then k=o; \
         elif [ -h \"$p\" ]; then k=l; \
         else continue; fi; at=$n; fi; \
         done; echo \"$at $k\""
    )
}

/// What `host`, reached by `link`, has at the first of `paths` that is there.
/// The wait ends once `wanted` has nobody holding it.
pub fn ask(
    link: &Link,
    host: &str,
    paths: &[&Path],
    ask: Ask,
    wanted: &Weak<()>,
) -> Result<Answer> {
    if paths.is_empty() {
        return Ok(Answer::Nothing);
    }
    let mut asked = String::new();
    for path in paths {
        let text = path.to_str().filter(|_| askable(path));
        asked.push_str(text.ok_or_else(|| anyhow!("a path that can't be asked about"))?);
        asked.push('\n');
    }
    let ran = run(link, host, &script(ask), &asked, ask, wanted)?;
    match read_answer(&ran.out, paths.len(), ask) {
        Some(Answer::File { at, .. }) if ran.code != Some(0) && ask == Ask::Bytes => {
            let path = paths[at].display();
            let why = spyc_jar::clean::shown(
                &last_line(&String::from_utf8_lossy(&ran.err)),
                spyc_jar::client::SHOWN_AT_MOST,
            );
            bail!("{host}:{path} couldn't be read: {why}")
        }
        Some(answer) => Ok(answer),
        None => bail!("{host} gave no answer spyc can use, so nothing was read"),
    }
}

/// What an `ssh` left.
struct Ran {
    code: Option<i32>,
    out: Vec<u8>,
    err: Vec<u8>,
}

/// Why a wait was ended before its `ssh` ended by itself.
enum Stop {
    NotWanted,
    TooMuch,
    TooLong,
}

fn run(
    link: &Link,
    host: &str,
    script: &str,
    input: &str,
    ask: Ask,
    wanted: &Weak<()>,
) -> Result<Ran> {
    let mut command = link.script_command(script).map_err(|why| anyhow!(why))?;
    let (mut out, out_theirs) = crate::child_io::output()?;
    let (mut err, err_theirs) = crate::child_io::output()?;
    command
        .stdin(crate::child_io::input(input.as_bytes())?)
        .stdout(out_theirs)
        .stderr(err_theirs);
    let mut child = crate::fork_lock::forking(|| command.spawn())
        .map_err(|e| anyhow!("run {}: {e}", link.program.display()))?;
    drop(command);
    let most = ask.most() + 1 + NOISE;
    let until = Instant::now() + ask.wait();
    let ended = loop {
        if let Some(status) = child.try_wait()? {
            break Ok(status);
        }
        if let Some(stop) = stop(wanted, &[&out, &err], most, until) {
            break Err(stop);
        }
        std::thread::sleep(LOOK_AGAIN);
    };
    let status = match ended {
        Ok(status) => status,
        Err(stop) => {
            // It is this function's own child, not yet waited for.
            let _ = child.kill();
            let _ = child.wait();
            match stop {
                Stop::NotWanted => bail!("given up"),
                Stop::TooMuch => {
                    bail!("{host} sent more than was asked for, so its answer was dropped")
                }
                Stop::TooLong => bail!(
                    "{host} hasn't answered within {} s, so spyc stopped waiting",
                    ask.wait().as_secs()
                ),
            }
        }
    };
    // `ssh`'s own exit for a connection that went.
    if matches!(status.code(), None | Some(255)) {
        bail!("the link to {host} was lost while it answered: try again once the tab is back");
    }
    if out.metadata()?.len() > most {
        bail!("{host} sent more than was asked for, so its answer was dropped");
    }
    Ok(Ran {
        code: status.code(),
        out: crate::child_io::written(&mut out, most)?,
        err: crate::child_io::written(&mut err, NOISE)?,
    })
}

/// Why the wait is over, if it is.
fn stop(wanted: &Weak<()>, sent: &[&File], most: u64, until: Instant) -> Option<Stop> {
    if wanted.strong_count() == 0 {
        return Some(Stop::NotWanted);
    }
    let too_much = |file: &&File| file.metadata().is_ok_and(|m| m.len() > most);
    if sent.iter().any(too_much) {
        return Some(Stop::TooMuch);
    }
    (Instant::now() >= until).then_some(Stop::TooLong)
}

/// `out` read as the script's answer about `count` paths; `None` when it isn't
/// one.
fn read_answer(out: &[u8], count: usize, ask: Ask) -> Option<Answer> {
    let mut rest = out;
    loop {
        let end = rest.iter().position(|&b| b == b'\n')?;
        let line = &rest[..end];
        rest = &rest[end + 1..];
        if line == ANSWER.as_bytes() {
            break;
        }
    }
    let end = rest.iter().take(16).position(|&b| b == b'\n')?;
    let said = std::str::from_utf8(&rest[..end]).ok()?;
    let mut bytes = rest[end + 1..].to_vec();
    let (number, kind) = said.split_once(' ')?;
    let number: usize = number.parse().ok()?;
    if (number, kind) == (0, "n") {
        return Some(Answer::Nothing);
    }
    let at = number.checked_sub(1).filter(|at| *at < count)?;
    Some(match kind {
        "f" => {
            let most = usize::try_from(ask.most()).unwrap_or(usize::MAX);
            let more = bytes.len() > most;
            bytes.truncate(most);
            Answer::File { at, bytes, more }
        }
        "d" => Answer::Folder(at),
        "o" => Answer::Other(at),
        "l" => Answer::BrokenLink(at),
        "u" => Answer::Unreadable(at),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The far user's own shell reads the scripts inside single quotes first.
    #[test]
    fn the_scripts_hold_nothing_a_login_shell_would_read() {
        for ask in [Ask::WhatIsThere, Ask::Bytes] {
            for c in ['\'', '\\', '!', '\n'] {
                assert!(!script(ask).contains(c), "{c:?} in {}", script(ask));
            }
        }
    }

    #[test]
    fn a_path_is_asked_about_only_whole_and_as_it_shows() {
        assert!(askable(Path::new("/srv/it's a $(b)/-n.rs")));
        for path in [
            "",
            "a.rs",
            "-n",
            "~/a",
            "/a\nb",
            "/a\u{1b}[2J",
            "/a\u{202e}b",
        ] {
            assert!(!askable(Path::new(path)), "{path:?}");
        }
        assert!(!askable(Path::new(&format!("/{}", "a".repeat(LONGEST)))));
        use std::os::unix::ffi::OsStrExt;
        let not_text = std::ffi::OsStr::from_bytes(b"/a\xff");
        assert!(!askable(Path::new(not_text)));
    }

    /// A host says which of the paths asked about it means by a number alone:
    /// one that isn't theirs, or anything else, is no answer.
    #[test]
    fn an_answer_is_read_strictly() {
        let read = |out: &[u8]| read_answer(out, 2, Ask::Bytes);
        let file = |at, bytes: &[u8], more| {
            Some(Answer::File {
                at,
                bytes: bytes.to_vec(),
                more,
            })
        };
        assert_eq!(
            read(b"motd\n\nspyc-answers\n2 f\na\nspyc-answers\n1 d\n"),
            file(1, b"a\nspyc-answers\n1 d\n", false),
            "the file's own text is no answer"
        );
        assert_eq!(read(b"spyc-answers\n1 d\n"), Some(Answer::Folder(0)));
        assert_eq!(read(b"spyc-answers\n0 n\n"), Some(Answer::Nothing));
        for lie in [
            &b""[..],
            b"1 f\nx",
            b"spyc-answers\n",
            b"spyc-answers\n1 f",
            b"spyc-answers\n0 f\nx",
            b"spyc-answers\n3 f\nx",
            b"spyc-answers\n-1 f\nx",
            b"spyc-answers\n99999999999999999999999 f\nx",
            b"spyc-answers\n1 x\n",
            b"spyc-answers\n1\n",
            b"spyc-answers\n\xff f\n",
        ] {
            assert_eq!(read(lie), None, "{lie:?}");
        }
        let long = [
            &b"spyc-answers\n1 f\n"[..],
            &vec![b'a'; 1 + 5 * 1024 * 1024],
        ]
        .concat();
        let Some(Answer::File { bytes, more, .. }) = read(&long) else {
            panic!("no file");
        };
        assert_eq!((bytes.len() as u64, more), (MOST, true));
    }
}
